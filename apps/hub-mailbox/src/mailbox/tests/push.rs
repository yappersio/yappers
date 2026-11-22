//! The existing R5 gateway is invoked only after durable content-free wake claims.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::fixture::*;
use crate::push::gateway::{BatchError, WakeSink};
use hub_core::{
    push::{
        PushGatewayKeyId, PushWake, PushWakeClass, PushWakeResult,
        SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES, SealedPushRegistration,
    },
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

async fn committed_wake() -> Fixture {
    let f = Fixture::with_push(20, true).await;
    let registration = SealedPushRegistration {
        version: WireVersion::new(),
        gateway_key_id: PushGatewayKeyId([4; 8]),
        hpke_enc: [5; 32],
        ciphertext: BoundedBytes::new(vec![6; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES]).unwrap(),
        ext: Default::default(),
    };
    let reply: PushWakeReply = call(
        &f.session,
        FrameKind::PUSH_SET,
        70,
        &PushSet {
            decision_version: 1,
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
    let reply: PutReply = call(&f.session, FrameKind::PUT, 71, &request).await;
    assert_eq!(reply.state, PutState::COMMITTED);
    f
}

#[tokio::test]
async fn a_wake_grant_wakes_its_slot_into_the_existing_wake_row_path() {
    let f = Fixture::with_push(30, true).await;
    let registration = SealedPushRegistration {
        version: WireVersion::new(),
        gateway_key_id: PushGatewayKeyId([4; 8]),
        hpke_enc: [5; 32],
        ciphertext: BoundedBytes::new(vec![6; SEALED_PUSH_REGISTRATION_CIPHERTEXT_BYTES]).unwrap(),
        ext: Default::default(),
    };
    let reply: PushWakeReply = call(
        &f.session,
        FrameKind::PUSH_SET,
        72,
        &PushSet {
            decision_version: 1,
            registration: Some(
                BoundedBytes::new(encode_canonical_body(&registration).unwrap()).unwrap(),
            ),
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(reply.state, PushState::ACCEPTED);

    let waker_seed = 203_u8;
    let waker_endpoint = *iroh::SecretKey::from_bytes(&[waker_seed; 32])
        .public()
        .as_bytes();
    let tag = [88; 32];
    let grant_id = allocation_binding::grant_id(f.recovery.allocation(), &tag).unwrap();
    let wake_grant = WakeGrant {
        id: grant_id,
        slot: f.slots[0],
        waker_endpoint,
        revision: 1,
        wakes_per_hour: 30,
        not_after_ms: f.clock.wall_ms + 60_000,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    let grant_update = GrantUpdate {
        kind: GrantKind::WAKE,
        id: grant_id,
        payload: BoundedBytes::new(encode_canonical_body(&wake_grant).unwrap()).unwrap(),
        ext: AllocationBindingExtensions::new(tag),
    };
    let reply: GrantBatchReply = call(
        &f.session,
        FrameKind::GRANT_BATCH,
        73,
        &GrantBatch {
            grants: BoundedVec::new(vec![CanonicalBytes::from_value(&grant_update).unwrap()])
                .unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(
        reply.results.as_slice()[0].decode().unwrap().state,
        hub_core::mailbox::inbox::GrantResultState::APPLIED
    );

    let service_endpoint = f
        .service
        .shared
        .store()
        .unwrap()
        .config()
        .endpoint_key
        .into_bytes();
    let waker = connect(&f.network, service_endpoint, waker_seed).await;
    let reply: PushWakeReply = call(
        &waker,
        FrameKind::SPACE_WAKE,
        74,
        &SpaceWake {
            entries: BoundedVec::new(vec![(grant_id, f.slots[0])]).unwrap(),
            ext: Default::default(),
        },
    )
    .await;
    assert_eq!(reply.state, PushState::ACCEPTED);
    let later = hub_mailbox_store::ClockSample {
        wall_ms: f.clock.wall_ms + 3_001,
        monotonic_ms: f.clock.monotonic_ms + 3_001,
    };
    let wakes = f
        .service
        .shared
        .store()
        .unwrap()
        .take_wakes(later)
        .unwrap()
        .into_outcome();
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].wake().class, PushWakeClass::MESSAGE);
    f.close().await;
}

#[tokio::test]
async fn committed_call_custody_precedes_the_existing_r5_gateway_batch() {
    let f = committed_wake().await;
    let sink = Recorder::default();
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

struct Refusing(Result<Vec<PushWakeResult>, BatchError>);
impl WakeSink for Refusing {
    async fn send(&self, _: Vec<PushWake>) -> Result<Vec<PushWakeResult>, BatchError> {
        self.0.clone()
    }
}

#[tokio::test]
async fn gateway_batch_refusals_and_count_mismatches_preserve_the_bounded_durable_retry() {
    for (result, wait) in [
        (Err(BatchError::Retry), 1_000),
        (Err(BatchError::Unintroduced), 1_000),
        (
            Err(BatchError::RateLimited(std::time::Duration::ZERO)),
            1_000,
        ),
        (Err(BatchError::Refused), 60_000),
        (
            Err(BatchError::RateLimited(std::time::Duration::from_secs(180))),
            60_000,
        ),
        (
            Err(BatchError::RateLimited(std::time::Duration::from_secs(2))),
            2_000,
        ),
        (Ok(Vec::new()), 60_000),
    ] {
        let f = committed_wake().await;
        let turn = super::super::push::flush_turn_with(&Refusing(result), &f.service)
            .await
            .unwrap();
        assert_eq!(turn.attempted, 1);
        assert_eq!(
            turn.retry_after,
            Some(std::time::Duration::from_millis(wait))
        );
        let mut before = f.clock;
        before.wall_ms += wait - 1;
        before.monotonic_ms += wait - 1;
        assert!(
            f.service
                .shared
                .store()
                .unwrap()
                .take_wakes(before)
                .unwrap()
                .into_outcome()
                .is_empty()
        );
        before.wall_ms += 1;
        before.monotonic_ms += 1;
        assert_eq!(
            f.service
                .shared
                .store()
                .unwrap()
                .take_wakes(before)
                .unwrap()
                .into_outcome()
                .len(),
            1
        );
        f.close().await;
    }
}
