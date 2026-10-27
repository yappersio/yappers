//! Auth reads avoid durable writer queueing, and startup requires an explicit runtime.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::tests::fixture::Fixture;
use hub_core::{
    bounded::BoundedBytes, codec::encode_canonical_body, mailbox_next::ops::MailboxFrame,
};
use std::sync::Condvar;

#[test]
fn construction_without_a_current_runtime_is_a_local_typed_error() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let f = runtime.block_on(Fixture::new(49));
    assert!(matches!(
        Scheduler::new(Arc::clone(&f.service.shared)),
        Err(ServiceStartError::MissingRuntime)
    ));
    runtime.block_on(f.close());
}

#[tokio::test]
async fn authentication_without_activation_progresses_while_the_writer_is_busy() {
    let f = Fixture::new(51).await;
    let barrier = Arc::new((Mutex::new(false), Condvar::new()));
    let blocked = Arc::clone(&barrier);
    let (entered, waiting) = oneshot::channel();
    let entered = Mutex::new(Some(entered));
    *f.service.shared.execution_hook.lock().unwrap() = Some(Arc::new(move |kind| {
        if kind != FrameKind::SLOT_SET {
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
    let mut roster = f.roster.clone();
    roster.revision += 1;
    let control = f.control(roster, FrameKind::SLOT_SET, 180, 0, &f.session);
    let session = f.session.clone();
    let writing = tokio::spawn(async move {
        session
            .exchange(
                MailboxFrame {
                    kind: FrameKind::SLOT_SET,
                    request_id: [180; 16],
                    payload: BoundedBytes::new(encode_canonical_body(&control).unwrap()).unwrap(),
                    ext: Default::default(),
                },
                1,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), waiting)
        .await
        .unwrap()
        .unwrap();
    let answer =
        tokio::time::timeout(Duration::from_secs(2), f.authenticate(&f.session, 0, 182)).await;
    let (gate, changed) = barrier.as_ref();
    *gate.lock().unwrap() = true;
    changed.notify_all();
    writing.await.unwrap().unwrap();
    f.close().await;
    assert!(answer.is_ok(), "Auth waited behind the blocked writer");
}
