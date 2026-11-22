//! Explicit preverification proves no writer dependency and cheap refusal ordering.

use super::*;
use hub_crypto::work::{WorkEvaluator, WorkParams, mailbox_work_challenge};

fn bad_solution(mut request: RequestPut) -> RequestPut {
    let mut admission = request.admission.decode().unwrap();
    let mut proof =
        hub_core::codec::decode_canonical_body::<WorkProof>(admission.payload.as_slice()).unwrap();
    proof.solution = [1; 16];
    admission.payload = BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
    request.admission = CanonicalBytes::from_value(&admission).unwrap();
    request
}

#[test]
fn argon_preverification_finishes_while_writer_is_unavailable() {
    let f = Fixture::new(1);
    install(&f, &policy(&f, 9, true), 1);
    let context = f.context(0, 50);
    let mut request = public(&f, 10, 9, 30);
    let mut admission = request.admission.decode().unwrap();
    let mut proof =
        hub_core::codec::decode_canonical_body::<WorkProof>(admission.payload.as_slice()).unwrap();
    let mut offer = proof.offer.decode().unwrap();
    offer.bits = 1;
    offer = f
        .endpoint
        .sign_work_offer(f.store.config().store_id, f.endpoint.public_key(), offer)
        .unwrap();
    proof.offer = CanonicalBytes::from_value(&offer).unwrap();
    let challenge = mailbox_work_challenge(f.store.config().store_id, proof.offer.as_bytes());
    let mut evaluator = WorkEvaluator::new(WorkParams::STANDARD).unwrap();
    proof.solution = (0_u128..128)
        .map(u128::to_le_bytes)
        .find(|nonce| {
            evaluator
                .work_bits(
                    &challenge,
                    &hub_core::request_work::RequestWork { nonce: *nonce },
                )
                .unwrap()
                >= 1
        })
        .unwrap();
    admission.payload = BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap();
    request.admission = CanonicalBytes::from_value(&admission).unwrap();
    // The held writer makes any hidden writer acquisition deadlock. Preparation
    // and the real STANDARD Argon2 evaluation complete using reads/pure work.
    let guard = f.store.lock_writer().unwrap();
    let pending = f
        .store
        .prepare_request_work(f.clock, &context, &request)
        .unwrap()
        .unwrap();
    let verified = pending.verify().unwrap();
    assert!(!spent(&f, 30));
    drop(guard);
    f.store
        .request_put_verified(f.clock, &context, &request, Some(&verified))
        .unwrap()
        .into_outcome();
    assert!(spent(&f, 30));
}

#[test]
fn duplicate_and_rate_refusal_do_not_create_work_jobs() {
    let f = Fixture::new(1);
    install(&f, &policy(&f, 9, true), 1);
    f.store
        .request_put(f.clock, &f.context(0, 10), &public(&f, 10, 9, 10))
        .unwrap()
        .into_outcome();
    // This requester's own hourly budget to the target (6) is spent.
    fill_requester(&f, f.context(0, 50).remote_endpoint, 5);
    let duplicate = bad_solution(public(&f, 10, 9, 40));
    assert!(
        f.store
            .prepare_request_work(f.clock, &f.context(0, 50), &duplicate)
            .unwrap()
            .is_none()
    );
    let over_limit = bad_solution(public(&f, 16, 9, 41));
    assert!(matches!(
        f.store
            .prepare_request_work(f.clock, &f.context(0, 51), &over_limit),
        Err(StoreError::RetryLater)
    ));
    assert!(!spent(&f, 40));
    assert!(!spent(&f, 41));
}

#[test]
fn commit_rechecks_context_bytes_expiry_and_concurrent_nonce_spend() {
    let f = Fixture::new(1);
    install(&f, &policy(&f, 9, true), 1);
    let context = f.context(0, 50);
    let request = public(&f, 10, 9, 30);
    let verified = f
        .store
        .prepare_request_work(f.clock, &context, &request)
        .unwrap()
        .unwrap()
        .verify()
        .unwrap();
    assert!(matches!(
        f.store
            .request_put_verified(f.clock, &f.context(0, 51), &request, Some(&verified)),
        Err(StoreError::Denied)
    ));
    assert!(matches!(
        f.store
            .request_put_verified(f.clock, &context, &public(&f, 11, 9, 30), Some(&verified)),
        Err(StoreError::Denied)
    ));
    // Another valid request can use this still-unspent nonce before our commit.
    let second = public(&f, 11, 9, 30);
    f.store
        .request_put(f.clock, &context, &second)
        .unwrap()
        .into_outcome();
    assert!(matches!(
        f.store
            .request_put_verified(f.clock, &context, &request, Some(&verified)),
        Err(StoreError::Denied)
    ));
    let expiry_request = public(&f, 12, 9, 31);
    let expiry_work = f
        .store
        .prepare_request_work(f.clock, &context, &expiry_request)
        .unwrap()
        .unwrap()
        .verify()
        .unwrap();
    let after = crate::ClockSample {
        wall_ms: f.clock.wall_ms + 120_001,
        monotonic_ms: f.clock.monotonic_ms + 120_001,
    };
    assert!(matches!(
        f.store
            .request_put_verified(after, &context, &expiry_request, Some(&expiry_work)),
        Err(StoreError::Denied)
    ));
    assert!(!spent(&f, 31));
}

#[test]
fn current_policy_is_rechecked_after_evaluation() {
    let f = Fixture::new(1);
    install(&f, &policy(&f, 9, true), 1);
    let context = f.context(0, 50);
    let request = public(&f, 10, 9, 30);
    let verified = f
        .store
        .prepare_request_work(f.clock, &context, &request)
        .unwrap()
        .unwrap()
        .verify()
        .unwrap();
    install(&f, &policy(&f, 9, false), 2);
    assert!(matches!(
        f.store
            .request_put_verified(f.clock, &context, &request, Some(&verified)),
        Err(StoreError::Denied)
    ));
    assert!(!spent(&f, 30));
}
