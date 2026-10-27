//! The existing R5 gateway is invoked only after durable content-free wake claims.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use crate::push::gateway::{BatchError, WakeSink};
use hub_core::{
    push::{PushGatewayKeyId, PushWake, PushWakeClass, PushWakeResult, SealedPushRegistration},
    wire::WireVersion,
};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Default)]
struct Recorder {
    calls: AtomicUsize,
    wakes: Mutex<Vec<PushWake>>,
}
impl WakeSink for Recorder {
    async fn send(&self, wakes: Vec<PushWake>) -> Result<Vec<PushWakeResult>, BatchError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let replies = vec![PushWakeResult::SENT; wakes.len()];
        self.wakes.lock().unwrap().extend(wakes);
        Ok(replies)
    }
}

#[tokio::test]
async fn committed_call_custody_precedes_the_existing_r5_gateway_batch() {
    let f = Fixture::with_push(20, true).await;
    let registration = SealedPushRegistration {
        version: WireVersion::new(),
        gateway_key_id: PushGatewayKeyId([4; 8]),
        hpke_enc: [5; 32],
        ciphertext: BoundedBytes::new(vec![6; 272]).unwrap(),
        ext: Default::default(),
    };
    let reply: PushWakeReply = call(
        &f.session,
        FrameKind::PUSH_SET,
        70,
        &PushSet {
            registration: Some(
                BoundedBytes::new(encode_canonical_body(&registration).unwrap()).unwrap(),
            ),
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(reply.state, PushState::ACCEPTED);
    let mut request = f.put(71);
    let mut copy = request.copy.decode().unwrap();
    let mut header = copy.header.decode().unwrap();
    header.wake = Wake::CALL;
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    request.copy = CanonicalBytes::from_value(&copy).unwrap();
    request.signature = f
        .writer
        .sign_command(
            f.session.binding().exporter(),
            &[71; 16],
            FrameKind::PUT.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let sink = Recorder::default();
    let reply: PutReply = call(&f.session, FrameKind::PUT, 71, &request).await;
    assert_eq!(reply.state, PutState::COMMITTED);
    assert_eq!(sink.calls.load(Ordering::SeqCst), 0);
    let first = super::super::push::flush_with(&sink, &f.service)
        .await
        .unwrap();
    let second = super::super::push::flush_with(&sink, &f.service)
        .await
        .unwrap();
    assert_eq!(first + second, 1);
    assert_eq!(sink.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        sink.wakes.lock().unwrap().first().unwrap().class,
        PushWakeClass::CALL
    );
    assert_eq!(
        super::super::push::flush_with(&sink, &f.service)
            .await
            .unwrap(),
        0
    );
    f.close().await;
}
