//! Cancelling an awaiter cannot free source capacity while blocking preparation still runs.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::mailbox::tests::fixture::Fixture;
use hub_core::mailbox::requests::Describe;
use std::sync::{Condvar, atomic::AtomicBool};

async fn input(id: u8) -> Input {
    let body = Describe {
        signup: None,
        ext: Default::default(),
    };
    let request = super::resource_tests::capture(
        FrameKind::DESCRIBE,
        &[id],
        hub_core::codec::encode_canonical_body(&body).unwrap(),
    )
    .await
    .pop()
    .unwrap();
    let (frame, bytes, resources) = request.into_parts();
    drop(frame);
    let (receive, response_context) = resources.into_parts();
    Input {
        operation: Operation::Describe(Describe {
            signup: None,
            ext: Default::default(),
        }),
        observation: crate::mailbox::stats::Observation::Other,
        context: RequestContext {
            exporter: [1; 32],
            request_id: [id; 16],
            remote_endpoint: [99; 32],
        },
        actor: None,
        kind: FrameKind::DESCRIBE,
        bytes,
        prepared: Prepared::None,
        receive,
        response_context,
    }
}

#[tokio::test]
async fn cancelled_blocking_preparation_keeps_its_source_lease_until_completion() {
    let f = Fixture::new(25).await;
    let scheduler = Arc::new(Scheduler::new(Arc::clone(&f.service.shared)).unwrap());
    let barrier = Arc::new((Mutex::new(false), Condvar::new()));
    let blocked = Arc::clone(&barrier);
    let (entered, waiting) = oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let first = AtomicBool::new(true);
    *f.service.shared.preparation_hook.lock().unwrap() = Some(Arc::new(move |kind| {
        if kind != FrameKind::DESCRIBE || !first.swap(false, Ordering::SeqCst) {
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
    let running = Arc::clone(&scheduler);
    let pending =
        tokio::spawn(async move { running.submit(input(81).await, direct_source()).await });
    tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap();
    pending.abort();
    assert!(matches!(pending.await,Err(error) if error.is_cancelled()));
    let mut executing = Vec::new();
    for _ in 0..3 {
        executing.push(
            scheduler
                .admission
                .acquire(direct_source(), admission::Class::Ordinary, false)
                .unwrap(),
        );
    }
    let blocked_result = scheduler.submit(input(85).await, direct_source()).await;
    let retained = matches!(
        blocked_result,
        Err(SubmitError::Store(StoreError::RetryLater))
    );
    let (gate, changed) = barrier.as_ref();
    *gate.lock().unwrap() = true;
    changed.notify_all();
    drop(executing);
    tokio::time::timeout(Duration::from_secs(2), scheduler.shutdown())
        .await
        .unwrap()
        .unwrap();
    f.close().await;
    assert!(
        retained,
        "cancelled CPU work released its source lease too soon"
    );
}

/// A direct source: per-source caps apply to direct sources only.
fn direct_source() -> Source {
    Source::of(Some(std::net::Ipv4Addr::new(198, 51, 100, 1).into()))
}
