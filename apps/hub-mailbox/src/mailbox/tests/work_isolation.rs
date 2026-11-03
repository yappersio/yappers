//! A blocked nonzero public work job leaves established delivery and custody commits usable.

use super::fixture::*;
use hub_core::mailbox::{
    inbox::{Ack, AckDisposition, AckEntry, Pending},
    records::{RecordHead, RecordKind, RecoveryEnabled, RequestPolicy},
    request::{RequestBootstrap, RequestEntry},
    work::{Admission, AdmissionKind, WorkProof, WorkPurpose},
};
use std::{
    sync::{Arc, Condvar, Mutex, atomic::AtomicBool},
    time::Duration,
};

pub(in crate::mailbox) async fn install_policy(f: &Fixture, tag: u8, token: [u8; 32]) -> [u8; 16] {
    let entry = allocation_binding::request_entry_id(f.roster.allocation, &[tag; 32]).unwrap();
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
            invitation_token: token,
            authority_access_hash: [5; 32],
            root_signature: zero(),
            ext: Default::default(),
        })
        .unwrap(),
        enabled: RecoveryEnabled::ENABLED,
        stranger_per_hour: 6,
        invitation_per_hour: 32,
        ext: AllocationBindingExtensions::new([tag; 32]),
    };
    let page = encode_canonical_body(&policy).unwrap();
    let head = f.keys[0]
        .sign_record_head(
            f.roster.store_id,
            f.roster.allocation,
            RecordHead {
                kind: RecordKind::REQUEST_POLICY,
                revision: 1,
                record_id: [tag; 32],
                page_count: 1,
                total_bytes: u32::try_from(page.len()).unwrap(),
                digest: hub_crypto::mailbox::record_digest([page.as_slice()]).unwrap(),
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
        tag,
        &RecordPut {
            head: CanonicalBytes::from_value(&head).unwrap(),
            page_index: 0,
            page: BoundedBytes::new(page).unwrap(),
            retire_previous_day: 0,
            ext: Default::default(),
        },
    )
    .await;
    entry
}

pub(super) fn acknowledge(id: u8) -> Ack {
    Ack {
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&AckEntry {
                copy_id: CopyId::from_bytes([id; 32]),
                disposition: AckDisposition::STORED,
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        ext: Default::default(),
    }
}

struct Release(Arc<(Mutex<bool>, Condvar)>);
impl Drop for Release {
    fn drop(&mut self) {
        let (released, changed) = self.0.as_ref();
        *released.lock().unwrap() = true;
        changed.notify_all();
    }
}

#[tokio::test]
async fn nonzero_public_argon_preparation_does_not_block_ordinary_put_or_ack() {
    let f = Fixture::new(41).await;
    let entry = install_policy(&f, 120, [121; 32]).await;
    f.service.shared.work.record(
        WorkPurpose::REQUEST,
        f.clock.wall_ms - 60_000,
        Duration::from_millis(45_001),
    );
    let mut copy = f.copy(122, SizeClass::KIB_4);
    let mut header = copy.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes(entry);
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    let copy = CanonicalBytes::from_value(&copy).unwrap();
    let binding = hub_crypto::mailbox::request_work_binding(copy.as_bytes()).unwrap();
    let challenge: WorkChallengeReply = call(
        &f.session,
        FrameKind::WORK_CHALLENGE,
        121,
        binding.challenge(),
    )
    .await;
    let bits = challenge.offer.decode().unwrap().bits;
    assert_eq!(bits, 8);
    let work_challenge =
        hub_crypto::work::mailbox_work_challenge(f.roster.store_id, challenge.offer.as_bytes());
    let solution = tokio::task::spawn_blocking(move || {
        hub_crypto::work::solve_work(
            hub_crypto::work::WorkParams::STANDARD,
            &work_challenge,
            bits,
            &mut hub_crypto::OsEntropy,
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap()
        .nonce
    })
    .await
    .unwrap();
    let request = RequestPut {
        copy,
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::WORK,
            payload: BoundedBytes::new(
                encode_canonical_body(&WorkProof {
                    offer: challenge.offer,
                    solution,
                    ext: Default::default(),
                })
                .unwrap(),
            )
            .unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    };
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Release(Arc::clone(&gate));
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    *f.service.shared.preparation_hook.lock().unwrap() = Some(Arc::new(move |kind| {
        if kind != FrameKind::REQUEST_PUT {
            return;
        }
        if let Some(entered) = entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        let (released, changed) = gate.as_ref();
        let mut released = released.lock().unwrap();
        while !*released {
            released = changed.wait(released).unwrap();
        }
    }));
    let session = f.session.clone();
    let repeated = request.clone();
    let public = tokio::spawn(async move {
        call::<_, PutReply>(&session, FrameKind::REQUEST_PUT, 122, &request).await
    });
    tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap();
    let fresh = connect(
        &f.network,
        f.service
            .shared
            .store()
            .unwrap()
            .config()
            .endpoint_key
            .into_bytes(),
        98,
    )
    .await;
    let refused = tokio::time::timeout(
        Duration::from_secs(2),
        raw(&fresh, FrameKind::REQUEST_PUT, 126, &repeated),
    )
    .await
    .unwrap();
    assert_eq!(refused.kind, FrameKind::ERROR);
    let error: hub_core::mailbox::error::ErrorReply =
        decode_canonical_body(refused.payload.as_slice()).unwrap();
    assert_eq!(
        error.code,
        hub_core::mailbox::error::ErrorCode::RETRY_LATER,
        "a fresh relayed key cannot reserve the other public work slot"
    );
    let established = tokio::time::timeout(Duration::from_secs(2), async {
        let put: PutReply = call(&f.session, FrameKind::PUT, 123, &f.put(123)).await;
        let ack: AckReply = call(&f.session, FrameKind::ACK, 124, &acknowledge(123)).await;
        (put, ack)
    })
    .await;
    let still_blocked = !public.is_finished();
    drop(release);
    let (put, _) = established.unwrap();
    assert_eq!(put.state, PutState::COMMITTED);
    assert!(still_blocked, "the public preparation barrier was not held");
    assert_eq!(public.await.unwrap().state, PutState::COMMITTED);
    *f.service.shared.preparation_hook.lock().unwrap() = None;
    let pending: PendingReply = call(
        &f.session,
        FrameKind::PENDING,
        125,
        &Pending {
            after_seq: 0,
            limit: 64,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(pending.items.len(), 1);
    f.close().await;
}
