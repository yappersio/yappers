//! Frozen work bindings and standard proof evaluation.
//! Durable nonce spending and refusal are tested against the phase 2 store transaction.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::super::MailboxSigningKey;
use super::*;
use crate::{EntropyError, EntropySource, work::solve_work};
use hub_core::bounded::BoundedBytes;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::mailbox::copy::CopyHeader;
use hub_core::mailbox::ids::AllocationId;
use hub_core::mailbox::ids::CopyId;
use hub_core::mailbox::ids::GrantId;
use hub_core::mailbox::provisioning::Plan;
use hub_core::mailbox::work::WorkOffer;
use hub_core::wire::Ed25519Signature;
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

fn store() -> StoreId {
    StoreId::from_bytes([17; 16])
}
fn signer() -> MailboxSigningKey {
    MailboxSigningKey::from_seed(Zeroizing::new([9; 32]))
}
fn signup() -> SignupRequest {
    SignupRequest {
        allocation: AllocationId::from_bytes([1; 32]),
        recovery_key: [2; 32],
        recovery_encryption_key: [3; 32],
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    }
}
fn copy() -> Copy {
    Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([1; 32]),
            grant_id: GrantId::from_bytes([2; 16]),
            epoch: 1,
            not_after: 9000,
            wake: hub_core::mailbox::copy::Wake::MESSAGE,
            size_class: hub_core::mailbox::copy::SizeClass::KIB_4,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [3; 32],
        ciphertext: BoundedBytes::new(vec![4; 4096]).unwrap(),
        ext: Default::default(),
    }
}
fn proof(binding: &WorkBinding, bits: u8) -> WorkProof {
    let binding = binding.challenge();
    let mut offer = WorkOffer {
        purpose: binding.purpose,
        entry_id: binding.entry_id,
        subject: binding.subject,
        body_hash: binding.body_hash,
        writer_endpoint: [5; 32],
        expires_at: 120_000,
        bits,
        nonce: [6; 16],
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    offer.signature = signer()
        .sign_persistent(
            PersistentDomain::RequestWork,
            &[store().as_bytes()],
            &offer.unsigned_bytes().unwrap(),
        )
        .unwrap();
    WorkProof {
        offer: CanonicalBytes::from_value(&offer).unwrap(),
        solution: [0; 16],
        ext: Default::default(),
    }
}
fn verified(binding: &WorkBinding, proof: &WorkProof) -> VerifiedWorkOffer {
    verify_work_offer_bindings(
        store(),
        signer().public_key(),
        &[5; 32],
        1_000,
        binding,
        proof,
    )
    .unwrap()
}

#[test]
fn body_hashes_match_independent_python_transcript_vectors() {
    let signup = signup_work_binding(&signup()).unwrap();
    assert_eq!(
        data_encoding::HEXLOWER.encode(&signup.challenge().body_hash),
        "a571d454c34c73d672b98afe630cdea7c2bc2155c3b8a8e7085afd8035e5e6b4"
    );
    assert_eq!(
        signup.challenge().purpose,
        hub_core::mailbox::work::WorkPurpose::SIGNUP
    );
    assert_eq!(signup.challenge().entry_id, [0; 16]);
    assert_eq!(signup.challenge().subject, [1; 32]);
    let request = request_work_binding(&encode_canonical_body(&copy()).unwrap()).unwrap();
    assert_eq!(
        data_encoding::HEXLOWER.encode(&request.challenge().body_hash),
        "e617d7732b5e221948b4c07deeebd8f603d34970f3c79e00a9374001d5f5f4ad"
    );
    assert_eq!(
        request.challenge().purpose,
        hub_core::mailbox::work::WorkPurpose::REQUEST
    );
    assert_eq!(request.challenge().entry_id, [2; 16]);
}

#[test]
fn signup_excludes_work_signature_but_keeps_exact_plan_and_ext_value() {
    let mut request = signup();
    let original = signup_work_binding(&request).unwrap();
    request.signature = Ed25519Signature::from_bytes([7; 64]);
    request.work = Some(CanonicalBytes::from_value(&proof(&original, 0)).unwrap());
    assert_eq!(
        signup_work_binding(&request).unwrap().challenge().body_hash,
        original.challenge().body_hash
    );
    request.requested_plan = Some(CanonicalBytes::from_value(&Plan::DEFAULT_CERTIFICATE).unwrap());
    assert_ne!(
        signup_work_binding(&request).unwrap().challenge().body_hash,
        original.challenge().body_hash
    );
    request.requested_plan = None;
    request.ext = postcard::from_bytes(&[3, 4, 1, 9]).unwrap();
    assert_ne!(
        signup_work_binding(&request).unwrap().challenge().body_hash,
        original.challenge().body_hash
    );
    let mut request_copy = copy();
    let before = request_work_binding(&encode_canonical_body(&request_copy).unwrap()).unwrap();
    request_copy.ext = postcard::from_bytes(&[3, 2, 1, 9]).unwrap();
    let after = request_work_binding(&encode_canonical_body(&request_copy).unwrap()).unwrap();
    assert_ne!(before.challenge().body_hash, after.challenge().body_hash);
}

#[test]
fn offer_checks_purpose_signature_expiry_endpoint_store_and_frozen_body() {
    let binding = signup_work_binding(&signup()).unwrap();
    let proof = proof(&binding, 0);
    let key = signer().public_key();
    assert!(verify_work_offer_bindings(store(), key, &[5; 32], 120_000, &binding, &proof).is_ok());
    assert!(matches!(
        verify_work_offer_bindings(store(), key, &[5; 32], 120_001, &binding, &proof),
        Err(CryptoError::WorkOfferExpired)
    ));
    assert!(verify_work_offer_bindings(store(), key, &[7; 32], 1_000, &binding, &proof).is_err());
    assert!(
        verify_work_offer_bindings(
            StoreId::from_bytes([18; 16]),
            key,
            &[5; 32],
            1_000,
            &binding,
            &proof
        )
        .is_err()
    );
    let request_binding = request_work_binding(&encode_canonical_body(&copy()).unwrap()).unwrap();
    assert!(
        verify_work_offer_bindings(store(), key, &[5; 32], 1_000, &request_binding, &proof)
            .is_err()
    );
    let mut changed_body = signup();
    changed_body.recovery_key = [8; 32];
    let changed_binding = signup_work_binding(&changed_body).unwrap();
    assert!(
        verify_work_offer_bindings(store(), key, &[5; 32], 1_000, &changed_binding, &proof)
            .is_err()
    );
    let mut changed = proof.clone();
    let mut offer = changed.offer.decode().unwrap();
    offer.signature = Ed25519Signature::from_bytes([0; 64]);
    changed.offer = CanonicalBytes::from_value(&offer).unwrap();
    assert!(verify_work_offer_bindings(store(), key, &[5; 32], 1_000, &binding, &changed).is_err());
    changed = proof;
    changed.ext = postcard::from_bytes(&[3, 3, 1, 9]).unwrap();
    assert!(matches!(
        verify_work_offer_bindings(store(), key, &[5; 32], 1_000, &binding, &changed),
        Err(CryptoError::UnsupportedMailboxBody)
    ));
}

#[test]
fn zero_difficulty_skips_argon_and_requires_the_zero_solution() {
    let binding = signup_work_binding(&signup()).unwrap();
    let offer = verified(&binding, &proof(&binding, 0));
    assert_eq!(offer.bits(), 0);
    assert!(evaluate_work_solution(&offer, &[0; 16]).unwrap());
    assert!(!evaluate_work_solution(&offer, &[1; 16]).unwrap());
    assert_eq!(offer.store(), store());
    assert_eq!(offer.nonce(), &[6; 16]);
    assert_eq!(offer.expires_at(), 120_000);
}

struct Fixed;
impl EntropySource for Fixed {
    fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
        bytes.fill(3);
        Ok(())
    }
}

#[test]
fn nonzero_difficulty_uses_the_existing_standard_argon_evaluator() {
    let binding = signup_work_binding(&signup()).unwrap();
    let offer = verified(&binding, &proof(&binding, 1));
    let solved = solve_work(
        WorkParams::STANDARD,
        offer.challenge(),
        offer.bits(),
        &mut Fixed,
        &AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    assert!(evaluate_work_solution(&offer, &solved.nonce).unwrap());
}
