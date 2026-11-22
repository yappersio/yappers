//! All eighteen current operations cross the real in-memory handler and bounded scheduler.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    inbox::{Ack, AckDisposition, AckEntry, Get, Pending},
    records::{RecordHead, RecordKind},
    work::{Admission, AdmissionKind, WorkPurpose},
};

#[tokio::test]
async fn all_nineteen_operations_have_bounded_store_backed_handlers() {
    // Setup executes Describe.signup, Allocate, Auth and GrantBatch through the same handler.
    let mut f = Fixture::new(80).await;
    let _: PutReply = call(&f.session, FrameKind::PUT, 20, &f.put(20)).await;
    let mut status = Status {
        grant_id: f.grant,
        ids: BoundedVec::new(vec![CopyId::from_bytes([20; 32])]).unwrap(),
        signature: zero(),
        ext: Default::default(),
    };
    status.signature = f
        .writer
        .sign_command(
            f.session.binding().exporter(),
            &[21; 16],
            FrameKind::STATUS.code(),
            &status.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let status: StatusReply = call(&f.session, FrameKind::STATUS, 21, &status).await;
    assert_eq!(status.states.as_slice(), &[StatusState::COMMITTED]);
    let pending = Pending {
        after_seq: 0,
        limit: 64,
        ext: Default::default(),
    };
    let found: PendingReply = call(&f.session, FrameKind::PENDING, 22, &pending).await;
    assert_eq!(found.items.len(), 1);
    let got: GetReply = call(
        &f.session,
        FrameKind::GET,
        23,
        &Get {
            ids: BoundedVec::new(vec![CopyId::from_bytes([20; 32])]).unwrap(),
            byte_budget: 4096,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(got.state, GetState::BODY);
    let _: AckReply = call(
        &f.session,
        FrameKind::ACK,
        24,
        &Ack {
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&AckEntry {
                    copy_id: CopyId::from_bytes([20; 32]),
                    disposition: AckDisposition::STORED,
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    let found: PendingReply = call(&f.session, FrameKind::PENDING, 25, &pending).await;
    assert!(found.items.is_empty());

    let page = vec![7; 49];
    let head = f.keys[0]
        .sign_record_head(
            f.roster.store_id,
            f.roster.allocation,
            RecordHead {
                kind: RecordKind::RECOVERY,
                revision: 1,
                record_id: [8; 32],
                page_count: 1,
                total_bytes: 49,
                digest: hub_crypto::mailbox::record_digest([page.as_slice()]).unwrap(),
                plaintext_hash: [9; 32],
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
        26,
        &RecordPut {
            head: CanonicalBytes::from_value(&head).unwrap(),
            page_index: 0,
            page: BoundedBytes::new(page.clone()).unwrap(),
            retire_previous_day: 0,
            ext: Default::default(),
        },
    )
    .await;
    let record: RecordGetReply = call(
        &f.session,
        FrameKind::RECORD_GET,
        27,
        &RecordGet {
            kind: RecordKind::RECOVERY,
            record_id: None,
            page_index: 0,
            read_proof: None,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(record.page.as_slice(), page);
    let push: PushWakeReply = call(
        &f.session,
        FrameKind::PUSH_SET,
        28,
        &PushSet {
            decision_version: 1,
            registration: None,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(push.state, PushState::UNSUPPORTED);
    let wake: PushWakeReply = call(
        &f.session,
        FrameKind::SIBLING_WAKE,
        29,
        &SiblingWake {
            slots: BoundedVec::new(vec![f.slots[1]]).unwrap(),
            wake: Wake::MESSAGE,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(wake.state, PushState::UNSUPPORTED);
    let space_wake: PushWakeReply = call(
        &f.session,
        FrameKind::SPACE_WAKE,
        90,
        &SpaceWake {
            entries: BoundedVec::new(vec![(f.grant, f.slots[0])]).unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(space_wake.state, PushState::UNSUPPORTED);
    let challenge: WorkChallengeReply = call(
        &f.session,
        FrameKind::WORK_CHALLENGE,
        30,
        &WorkChallenge {
            purpose: WorkPurpose::SIGNUP,
            entry_id: [0; 16],
            subject: f.roster.allocation.into_bytes(),
            body_hash: [17; 32],
            ext: Default::default(),
        },
    )
    .await;
    // The fixture signed up from this endpoint today: a repeat costs 4 bits.
    assert_eq!(challenge.offer.decode().unwrap().bits, 4);
    let request = RequestPut {
        copy: CanonicalBytes::from_value(&f.copy(31, SizeClass::KIB_4)).unwrap(),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(vec![5; 32]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    };
    let refused = raw(&f.session, FrameKind::REQUEST_PUT, 31, &request).await;
    let refused: ErrorReply = decode_canonical_body(refused.payload.as_slice()).unwrap();
    assert_eq!(refused.code, ErrorCode::ADMISSION_DENIED);

    f.roster.revision = 2;
    let root = f
        .control(f.roster.clone(), FrameKind::PLAN_SET, 32, 0, &f.session)
        .roster;
    let mut plan = PlanSet {
        roster: root,
        actor_slot: f.slots[0],
        signature: zero(),
        ext: Default::default(),
    };
    plan.signature = f.keys[0]
        .sign_command(
            f.session.binding().exporter(),
            &[32; 16],
            FrameKind::PLAN_SET.code(),
            &plan.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _: ControlReply = call(&f.session, FrameKind::PLAN_SET, 32, &plan).await;
    f.roster.revision = 3;
    let request = f.control(f.roster.clone(), FrameKind::SLOT_SET, 33, 0, &f.session);
    let _: ControlReply = call(&f.session, FrameKind::SLOT_SET, 33, &request).await;
    f.roster.revision = 4;
    f.roster.epoch = 2;
    let root = f
        .control(f.roster.clone(), FrameKind::RESET, 34, 0, &f.session)
        .roster;
    let mut reset = Reset {
        roster: root,
        expected_revision: 3,
        signature: zero(),
        ext: Default::default(),
    };
    reset.signature = f
        .recovery
        .recovery_signing()
        .sign_command(
            f.session.binding().exporter(),
            &[34; 16],
            FrameKind::RESET.code(),
            &reset.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let _: ControlReply = call(&f.session, FrameKind::RESET, 34, &reset).await;
    f.close().await;
}
