//! Real signed preflight precedes failure accounting, and exhausted offers never reach evaluation.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::mailbox::{preparation::Prepared, protocol::Operation, tests::fixture::Fixture};
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        copy::SizeClass,
        ids::GrantId,
        ops::FrameKind,
        provisioning::SignupRequest,
        requests::{Describe, RequestPut},
        work::{Admission, AdmissionKind, WorkOffer, WorkProof},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::MailboxRootSecrets;
fn zero() -> Ed25519Signature {
    Ed25519Signature::from_bytes([0; 64])
}

use hub_mailbox_store::RequestContext;
use std::sync::atomic::Ordering;
mod pressure;

struct Signup {
    root: MailboxRootSecrets,
    body: SignupRequest,
    proof: WorkProof,
    context: RequestContext,
}
impl Signup {
    fn new(f: &Fixture, bits: u8) -> Self {
        let root = MailboxRootSecrets::derive(&[199; 64], f.roster.store_id).unwrap();
        let body = SignupRequest {
            allocation: root.allocation(),
            recovery_key: root.recovery_signing().public_key().into_bytes(),
            recovery_encryption_key: root.recovery_encryption().public_key().into_bytes(),
            requested_plan: None,
            work: None,
            signature: zero(),
            ext: Default::default(),
        };
        let context = RequestContext {
            exporter: [200; 32],
            request_id: [200; 16],
            remote_endpoint: [200; 32],
        };
        let binding = hub_crypto::mailbox::signup_work_binding(&body).unwrap();
        let challenge = binding.challenge();
        let offer = f
            .service
            .shared
            .config
            .endpoint_key
            .sign_work_offer(
                f.roster.store_id,
                f.service.shared.store().unwrap().config().endpoint_key,
                WorkOffer {
                    purpose: challenge.purpose,
                    entry_id: challenge.entry_id,
                    subject: challenge.subject,
                    body_hash: challenge.body_hash,
                    writer_endpoint: context.remote_endpoint,
                    expires_at: f.clock.wall_ms + 120_000,
                    bits,
                    nonce: [201; 16],
                    signature: zero(),
                    ext: Default::default(),
                },
            )
            .unwrap();
        let mut proof = WorkProof {
            offer: CanonicalBytes::from_value(&offer).unwrap(),
            solution: [1; 16],
            ext: Default::default(),
        };
        let verified = hub_crypto::mailbox::verify_work_offer_bindings(
            f.roster.store_id,
            f.service.shared.store().unwrap().config().endpoint_key,
            &context.remote_endpoint,
            f.clock.wall_ms,
            &binding,
            &proof,
        )
        .unwrap();
        proof.solution = (0..=u8::MAX)
            .map(|byte| [byte; 16])
            .find(|solution| {
                !hub_crypto::mailbox::evaluate_work_solution(&verified, solution).unwrap()
            })
            .unwrap();
        Self {
            root,
            body,
            proof,
            context,
        }
    }
    fn request(&self, proof: &WorkProof) -> Operation {
        let mut body = self.body.clone();
        body.work = Some(CanonicalBytes::from_value(proof).unwrap());
        Operation::Describe(
            self.root
                .recovery_signing()
                .sign_signup_describe(
                    Describe {
                        signup: Some(CanonicalBytes::from_value(&body).unwrap()),
                        ext: Default::default(),
                    },
                    &self.context.exporter,
                    &self.context.request_id,
                )
                .unwrap(),
        )
    }
    fn prepare(&self, f: &Fixture, proof: &WorkProof) -> Result<Prepared, StoreError> {
        f.service.shared.prepare(
            &self.request(proof),
            &self.context,
            FrameKind::DESCRIBE,
            crate::mailbox::scheduler::Source::Relayed,
        )
    }
}

#[tokio::test]
async fn three_invalid_nonzero_work_solutions_exhaust_offer_before_a_fourth_argon_pass() {
    let f = Fixture::new(53).await;
    let signup = Signup::new(&f, 8);
    let mut forged = signup.proof.clone();
    let mut offer = forged.offer.decode().unwrap();
    offer.signature = zero();
    forged.offer = CanonicalBytes::from_value(&offer).unwrap();
    // An attacker knowing a valid nonce cannot consume it with a bad signed offer.
    for _ in 0..5 {
        assert!(signup.prepare(&f, &forged).is_err());
    }
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 0);
    for _ in 0..3 {
        assert!(matches!(
            signup.prepare(&f, &signup.proof),
            Err(StoreError::Denied)
        ));
    }
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 3);
    for _ in 0..5 {
        assert!(matches!(
            signup.prepare(&f, &signup.proof),
            Err(StoreError::Denied)
        ));
    }
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 3);
    f.close().await;
}

#[tokio::test]
async fn a_valid_solution_without_admission_does_not_reset_an_offers_failure_count() {
    let f = Fixture::new(54).await;
    let signup = Signup::new(&f, 0);
    assert!(matches!(
        signup.prepare(&f, &signup.proof),
        Err(StoreError::Denied)
    ));
    let mut valid = signup.proof.clone();
    valid.solution = [0; 16];
    assert!(signup.prepare(&f, &valid).is_ok());
    for _ in 0..2 {
        assert!(matches!(
            signup.prepare(&f, &signup.proof),
            Err(StoreError::Denied)
        ));
    }
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 4);
    assert!(matches!(
        signup.prepare(&f, &valid),
        Err(StoreError::Denied)
    ));
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 4);
    f.close().await;
}

async fn public_request(f: &Fixture) -> (Operation, RequestContext) {
    let entry = crate::mailbox::tests::work_isolation::install_policy(f, 220, [221; 32]).await;
    let mut copy = f.copy(222, SizeClass::KIB_4);
    let mut header = copy.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes(entry);
    copy.header = CanonicalBytes::from_value(&header).unwrap();
    let copy = CanonicalBytes::from_value(&copy).unwrap();
    let binding = hub_crypto::mailbox::request_work_binding(copy.as_bytes()).unwrap();
    let context = RequestContext {
        exporter: [223; 32],
        request_id: [223; 16],
        remote_endpoint: [224; 32],
    };
    let challenge = f
        .service
        .shared
        .work_offer(&context, binding.challenge(), f.clock.wall_ms, None)
        .unwrap();
    assert_eq!(challenge.offer.decode().unwrap().bits, 0);
    let proof = WorkProof {
        offer: challenge.offer,
        solution: [0; 16],
        ext: Default::default(),
    };
    (
        Operation::Request(RequestPut {
            copy,
            admission: CanonicalBytes::from_value(&Admission {
                kind: AdmissionKind::WORK,
                payload: BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                ext: Default::default(),
            })
            .unwrap(),
            ext: Default::default(),
        }),
        context,
    )
}

#[tokio::test]
async fn full_public_failure_cache_still_verifies_valid_signup_work() {
    let f = Fixture::new(55).await;
    let signup = Signup::new(&f, 0);
    let mut valid = signup.proof.clone();
    valid.solution = [0; 16];
    f.service
        .shared
        .work
        .populate_failed_offers(WorkPurpose::REQUEST, f.clock.wall_ms)
        .unwrap();
    assert!(matches!(
        signup.prepare(&f, &valid),
        Ok(Prepared::Signup { work: Some(_), .. })
    ));
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 1);
    let (request, context) = public_request(&f).await;
    assert!(matches!(
        f.service.shared.prepare(
            &request,
            &context,
            FrameKind::REQUEST_PUT,
            crate::mailbox::scheduler::Source::Relayed
        ),
        Ok(Prepared::Request { work: Some(_), .. })
    ));
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 2);
    f.close().await;
}

#[tokio::test]
async fn full_signup_failure_cache_still_verifies_valid_public_work() {
    let f = Fixture::new(56).await;
    let (request, context) = public_request(&f).await;
    f.service
        .shared
        .work
        .populate_failed_offers(WorkPurpose::SIGNUP, f.clock.wall_ms)
        .unwrap();
    assert!(matches!(
        f.service.shared.prepare(
            &request,
            &context,
            FrameKind::REQUEST_PUT,
            crate::mailbox::scheduler::Source::Relayed
        ),
        Ok(Prepared::Request { work: Some(_), .. })
    ));
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 1);
    let signup = Signup::new(&f, 0);
    let mut valid = signup.proof.clone();
    valid.solution = [0; 16];
    assert!(matches!(
        signup.prepare(&f, &valid),
        Ok(Prepared::Signup { work: Some(_), .. })
    ));
    assert_eq!(f.service.shared.work.evaluations.load(Ordering::SeqCst), 2);
    f.close().await;
}
