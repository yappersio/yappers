//! Real ledger transactions consume work only with certificate issuance and preserve retry identity.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::mailbox::work::{WorkOffer, WorkProof};
use hub_crypto::mailbox::MailboxRootSecrets;

fn work_signup(f: &Fixture, seed: u8, nonce: u8) -> Describe {
    let root = MailboxRootSecrets::derive(&[seed; 64], f.store.config().store_id).unwrap();
    let mut signup = SignupRequest {
        allocation: root.allocation(),
        recovery_key: root.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: root.recovery_encryption().public_key().into_bytes(),
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let binding = signup_work_binding(&signup).unwrap();
    let challenge = binding.challenge();
    let offer = f
        .endpoint
        .sign_work_offer(
            f.store.config().store_id,
            f.endpoint.public_key(),
            WorkOffer {
                purpose: challenge.purpose,
                entry_id: challenge.entry_id,
                subject: challenge.subject,
                body_hash: challenge.body_hash,
                writer_endpoint: f.contexts[0].remote_endpoint,
                expires_at: f.clock.wall_ms + 60_000,
                bits: 0,
                nonce: [nonce; 16],
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    signup.work = Some(
        CanonicalBytes::from_value(&WorkProof {
            offer: CanonicalBytes::from_value(&offer).unwrap(),
            solution: [0; 16],
            ext: Default::default(),
        })
        .unwrap(),
    );
    let ctx = f.context(0, 20);
    root.recovery_signing()
        .sign_signup_describe(
            Describe {
                signup: Some(CanonicalBytes::from_value(&signup).unwrap()),
                ext: Default::default(),
            },
            &ctx.exporter,
            &ctx.request_id,
        )
        .unwrap()
}

#[test]
fn refused_signup_keeps_offer_unspent_then_commit_and_retry_are_atomic() {
    let mut f = Fixture::new(1);
    let request = work_signup(&f, 3, 21);
    let context = f.context(0, 20);
    let key = [f.store.config().store_id.as_bytes().as_slice(), &[21; 16]].concat();
    let options = SignupOptions {
        certificate_id: [21; 16],
        require_work: true,
    };
    let limit = f.store.config.control_bytes;
    f.store.config.control_bytes = 0;
    assert!(matches!(
        f.store
            .signup(&context, &request, &f.service, options, f.clock),
        Err(StoreError::Full)
    ));
    assert!(
        tables::raw_get(
            &f.store.ledger.begin_read().unwrap(),
            schema::SPENT_WORK,
            &key
        )
        .unwrap()
        .is_none()
    );
    f.store.config.control_bytes = limit;
    let certificate = f
        .store
        .signup(&context, &request, &f.service, options, f.clock)
        .unwrap()
        .into_outcome();
    assert!(
        tables::raw_get(
            &f.store.ledger.begin_read().unwrap(),
            schema::SPENT_WORK,
            &key
        )
        .unwrap()
        .is_some()
    );
    let retry = f
        .store
        .signup(
            &context,
            &request,
            &f.service,
            SignupOptions {
                certificate_id: [22; 16],
                require_work: true,
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
    assert_eq!(
        hub_core::codec::encode_canonical_body(&certificate).unwrap(),
        hub_core::codec::encode_canonical_body(&retry).unwrap()
    );
    let another = work_signup(&f, 4, 21);
    assert!(matches!(
        f.store
            .signup(&context, &another, &f.service, options, f.clock),
        Err(StoreError::Denied)
    ));
    let f = f.reopen();
    assert!(
        tables::raw_get(
            &f.store.ledger.begin_read().unwrap(),
            schema::SPENT_WORK,
            &key
        )
        .unwrap()
        .is_some()
    );
}

#[test]
fn endpoint_and_store_enrollment_limits_apply_to_real_issuance() {
    let f = Fixture::new(1);
    let context = f.context(0, 20);
    let second = work_signup(&f, 3, 30);
    f.store
        .signup(
            &context,
            &second,
            &f.service,
            SignupOptions {
                certificate_id: [30; 16],
                require_work: false,
            },
            f.clock,
        )
        .unwrap()
        .into_outcome();
    let third = work_signup(&f, 4, 31);
    assert!(matches!(
        f.store.signup(
            &context,
            &third,
            &f.service,
            SignupOptions {
                certificate_id: [31; 16],
                require_work: false
            },
            f.clock
        ),
        Err(StoreError::RetryLater)
    ));
    let key = [f.store.config().store_id.as_bytes().as_slice(), &[31; 16]].concat();
    assert!(
        tables::raw_get(
            &f.store.ledger.begin_read().unwrap(),
            schema::SPENT_WORK,
            &key
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn existing_allocation_cannot_change_admitted_recovery_keys() {
    let f = Fixture::new(1);
    let context = f.context(0, 20);
    let other = MailboxRootSecrets::derive(&[5; 64], f.store.config().store_id).unwrap();
    let request = other
        .recovery_signing()
        .sign_signup_describe(
            Describe {
                signup: Some(
                    CanonicalBytes::from_value(&SignupRequest {
                        allocation: f.allocation,
                        recovery_key: other.recovery_signing().public_key().into_bytes(),
                        recovery_encryption_key: other
                            .recovery_encryption()
                            .public_key()
                            .into_bytes(),
                        requested_plan: None,
                        work: None,
                        signature: Ed25519Signature::from_bytes([0; 64]),
                        ext: Default::default(),
                    })
                    .unwrap(),
                ),
                ext: Default::default(),
            },
            &context.exporter,
            &context.request_id,
        )
        .unwrap();
    assert!(matches!(
        f.store.signup(
            &context,
            &request,
            &f.service,
            SignupOptions {
                certificate_id: [32; 16],
                require_work: false
            },
            f.clock
        ),
        Err(StoreError::Denied)
    ));
}

#[test]
fn signup_preparation_and_evaluation_need_no_writer_and_retry_needs_no_work() {
    let f = Fixture::new(1);
    let context = f.context(0, 20);
    let request = work_signup(&f, 3, 21);
    let options = SignupOptions {
        certificate_id: [21; 16],
        require_work: true,
    };
    let guard = f.store.lock_writer().unwrap();
    let verified = f
        .store
        .prepare_signup_work(&context, &request, options, f.clock)
        .unwrap()
        .unwrap()
        .verify()
        .unwrap();
    drop(guard);
    f.store
        .signup_verified(
            &context,
            &request,
            &f.service,
            options,
            f.clock,
            Some(&verified),
        )
        .unwrap()
        .into_outcome();
    assert!(
        f.store
            .prepare_signup_work(&context, &request, options, f.clock)
            .unwrap()
            .is_none()
    );
    let third = work_signup(&f, 4, 31);
    assert!(matches!(
        f.store
            .prepare_signup_work(&context, &third, options, f.clock),
        Err(StoreError::RetryLater)
    ));
}

/// MS-1: a signup cannot raise its own plan; only the operator's baseline
/// sets one above the default.
#[test]
fn a_signup_cannot_raise_its_own_plan() {
    let f = Fixture::new(1);
    let mut config = f.store.config().clone();
    let baseline = config.initial_plan();
    let mut larger = baseline.clone();
    larger.recovery_budget_bytes += 1;
    larger.authority_budget_bytes += 1;
    config.supported_plan = larger.clone();
    let request = |plan: &Plan| SignupRequest {
        allocation: hub_core::mailbox::ids::AllocationId::from_bytes([1; 32]),
        recovery_key: [2; 32],
        recovery_encryption_key: [3; 32],
        requested_plan: Some(CanonicalBytes::from_value(plan).unwrap()),
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    assert!(matches!(
        approved_plan(&request(&larger), None, &config),
        Err(StoreError::Quota)
    ));
    assert!(approved_plan(&request(&baseline), None, &config).unwrap() == baseline);
}

/// MS-4: past a quarter of the store's daily signups, a signup needs work;
/// an offer of 0 bits no longer passes.
#[test]
fn a_filling_signup_day_costs_work() {
    let f = Fixture::new(1);
    let day = f.clock.wall_ms / 86_400_000;
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::put(
                    tx,
                    schema::SIGNUP_COUNTS,
                    crate::work_floor::STORE_DAY_KEY,
                    &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                        bucket: day,
                        count: crate::work_floor::SIGNUPS_PER_DAY / 2,
                        ext: Default::default(),
                    },
                )
            })
            .unwrap()
            .into_outcome();
    }
    assert_eq!(f.store.signup_work_floor(f.clock).unwrap(), 8);
    let free_offer = work_signup(&f, 3, 21);
    assert!(matches!(
        f.store.signup(
            &f.context(0, 20),
            &free_offer,
            &f.service,
            SignupOptions {
                certificate_id: [21; 16],
                require_work: false,
            },
            f.clock
        ),
        Err(StoreError::WorkRequired)
    ));
}
