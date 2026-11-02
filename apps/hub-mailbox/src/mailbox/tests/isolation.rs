//! Auth is connection-bound and revocable; stores and unknown requests fail independently.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    inbox::Pending,
};

#[tokio::test]
async fn revocation_after_auth_takes_effect_on_the_existing_connection() {
    let f = Fixture::new(70).await;
    let other = connect(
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
    f.authenticate(&other, 1, 40).await;
    let mut roster = f.roster.clone();
    roster.revision += 1;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .as_slice()
            .iter()
            .filter(|slot| slot.decode().unwrap().slot != f.slots[0])
            .cloned()
            .collect(),
    )
    .unwrap();
    let request = f.control(roster, FrameKind::SLOT_SET, 41, 1, &other);
    let _: ControlReply = call(&other, FrameKind::SLOT_SET, 41, &request).await;
    let response = raw(
        &f.session,
        FrameKind::PENDING,
        42,
        &Pending {
            after_seq: 0,
            limit: 1,
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(response.kind, FrameKind::ERROR);
    let error: ErrorReply = decode_canonical_body(response.payload.as_slice()).unwrap();
    assert_eq!(error.code, ErrorCode::AUTH_FAILED);
    let _: PendingReply = call(
        &other,
        FrameKind::PENDING,
        43,
        &Pending {
            after_seq: 0,
            limit: 1,
            ext: Default::default(),
        },
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn two_in_memory_stores_keep_custody_and_unknown_operation_failures_local() {
    let first = Fixture::new(80).await;
    let second = Fixture::new(90).await;
    let _: PutReply = call(&first.session, FrameKind::PUT, 50, &first.put(50)).await;
    let _: PutReply = call(&second.session, FrameKind::PUT, 51, &second.put(51)).await;
    for fixture in [&first, &second] {
        let response = fixture
            .session
            .exchange(
                MailboxFrame {
                    kind: FrameKind::from_code(19).unwrap(),
                    request_id: [52; 16],
                    payload: BoundedBytes::new(vec![5]).unwrap(),
                    ext: Default::default(),
                },
                1,
            )
            .await
            .unwrap();
        let frame = &response.frames().first().unwrap().frame;
        let error: ErrorReply = decode_canonical_body(frame.payload.as_slice()).unwrap();
        assert_eq!(error.code, ErrorCode::UNSUPPORTED);
        assert_eq!(error.unsupported_kind.code(), 19);
        drop(response);
        let pending: PendingReply = call(
            &fixture.session,
            FrameKind::PENDING,
            53,
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .await;
        assert_eq!(pending.items.len(), 1);
    }
    first.close().await;
    second.close().await;
}

#[tokio::test]
async fn malformed_payload_is_refused_without_poisoning_the_connection() {
    let f = Fixture::new(60).await;
    let response = f
        .session
        .exchange(
            MailboxFrame {
                kind: FrameKind::PENDING,
                request_id: [54; 16],
                payload: BoundedBytes::new(vec![0]).unwrap(),
                ext: Default::default(),
            },
            1,
        )
        .await
        .unwrap();
    let error: ErrorReply =
        decode_canonical_body(response.frames().first().unwrap().frame.payload.as_slice()).unwrap();
    assert_eq!(error.code, ErrorCode::MALFORMED);
    drop(response);
    let _: PendingReply = call(
        &f.session,
        FrameKind::PENDING,
        55,
        &Pending {
            after_seq: 0,
            limit: 1,
            ext: Default::default(),
        },
    )
    .await;
    f.close().await;
}

#[tokio::test]
async fn shutdown_waits_for_an_admitted_read_that_can_upgrade_to_activity_write() {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;
    let f = Fixture::new(30).await;
    let barrier = Arc::new((Mutex::new(false), Condvar::new()));
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let blocked = Arc::clone(&barrier);
    *f.service.shared.execution_hook.lock().unwrap() = Some(Arc::new(move |kind| {
        if kind != FrameKind::PENDING {
            return;
        }
        if let Some(entered) = entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        let (gate, changed) = blocked.as_ref();
        let mut released = gate.lock().unwrap();
        while !*released {
            released = changed.wait(released).unwrap();
        }
    }));
    let session = f.session.clone();
    let reading = tokio::spawn(async move {
        call::<_, PendingReply>(
            &session,
            FrameKind::PENDING,
            56,
            &Pending {
                after_seq: 0,
                limit: 1,
                ext: Default::default(),
            },
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap();
    let service = Arc::clone(&f.service);
    let mut stopping = tokio::spawn(async move { service.shutdown().await });
    let early = tokio::time::timeout(Duration::from_millis(10), &mut stopping).await;
    let waited = early.is_err();
    let (gate, changed) = barrier.as_ref();
    *gate.lock().unwrap() = true;
    changed.notify_all();
    if waited {
        tokio::time::timeout(Duration::from_secs(2), stopping)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    } else {
        early.unwrap().unwrap().unwrap();
    }
    reading.await.unwrap();
    f.close().await;
    assert!(
        waited,
        "shutdown returned while admitted read work was still running"
    );
}
