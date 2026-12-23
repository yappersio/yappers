//! Real ledger transactions consume work only with certificate issuance and preserve retry identity.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::test_support::Fixture;
use hub_core::mailbox::work::{WorkOffer, WorkProof};
use hub_crypto::mailbox::MailboxRootSecrets;

fn work_signup(f: &Fixture, seed: u8, nonce: u8) -> Describe {
    work_signup_bits(f, seed, nonce, 0)
}

/// A signup whose offer asks `bits`, carrying a real solution.
fn work_signup_bits(f: &Fixture, seed: u8, nonce: u8, bits: u8) -> Describe {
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
                bits,
                nonce: [nonce; 16],
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let offer = CanonicalBytes::from_value(&offer).unwrap();
    let solution = if bits == 0 {
        [0; 16]
    } else {
        let challenge =
            hub_crypto::work::mailbox_work_challenge(f.store.config().store_id, offer.as_bytes());
        let mut evaluator =
            hub_crypto::work::WorkEvaluator::new(hub_crypto::work::WorkParams::STANDARD).unwrap();
        (0_u128..)
            .map(u128::to_le_bytes)
            .find(|nonce| {
                evaluator
                    .work_bits(
                        &challenge,
                        &hub_core::request_work::RequestWork { nonce: *nonce },
                    )
                    .unwrap()
                    >= u32::from(bits)
            })
            .unwrap()
    };
    signup.work = Some(
        CanonicalBytes::from_value(&WorkProof {
            offer,
            solution,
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
    // A store whose control budget is past the pressure line refuses a
    // signup: the new allocation would be unestablished.
    let budget = f.store.config.control_bytes;
    f.store.config.control_bytes = f.store.read(crate::counters::global).unwrap().control_bytes;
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
    f.store.config.control_bytes = budget;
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
fn a_repeating_endpoint_pays_more_and_keeps_its_daily_limit() {
    let f = Fixture::new(1);
    let context = f.context(0, 20);
    let floor = || {
        f.store
            .signup_work_floor(&context.remote_endpoint, f.clock)
            .unwrap()
    };
    assert_eq!(floor(), 0);
    f.store
        .signup(
            &context,
            &work_signup(&f, 5, 28),
            &f.service,
            options(28),
            f.clock,
        )
        .unwrap()
        .into_outcome();
    // This endpoint signed up once today: its next signup costs 4 bits.
    assert_eq!(floor(), crate::work_floor::REPEAT_SIGNUP_BITS);
    assert!(matches!(
        f.store.signup(
            &context,
            &work_signup(&f, 3, 29),
            &f.service,
            SignupOptions {
                certificate_id: [29; 16],
                require_work: false,
            },
            f.clock
        ),
        Err(StoreError::WorkRequired)
    ));
    let second = work_signup_bits(&f, 3, 30, crate::work_floor::REPEAT_SIGNUP_BITS);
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
    // A fresh allocation from the same endpoint today is a repeat: its free
    // offer is refused for work before any evaluation.
    let repeat = work_signup(&f, 4, 31);
    assert!(matches!(
        f.store
            .prepare_signup_work(&context, &repeat, options, f.clock),
        Err(StoreError::WorkRequired)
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

/// Writes `count` store-wide signups for the current hour, as if they had come.
fn fill_signup_hour(f: &Fixture, count: u32) {
    let hour = f.clock.wall_ms / crate::work_floor::HOUR_MS;
    let _writer = f.store.lock_writer().unwrap();
    f.store
        .ledger_write_locked(f.clock, false, |tx, _| {
            tables::put(
                tx,
                schema::SIGNUP_COUNTS,
                &crate::work_floor::counter_key(0xa1, hour, &[]),
                &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                    bucket: hour,
                    count,
                    ext: Default::default(),
                },
            )
        })
        .unwrap()
        .into_outcome();
}

fn options(id: u8) -> SignupOptions {
    SignupOptions {
        certificate_id: [id; 16],
        require_work: false,
    }
}

/// Decision 2026-11-22: load never refuses a signup. Past the old
/// 1,000-a-day budget (here 1,000 in this hour alone) the store asks for
/// work, not "retry later", and the floor keeps rising with load up to its
/// maximum; a signup with the work asked of it succeeds.
#[test]
fn signups_past_the_old_daily_budget_succeed_with_work() {
    let f = Fixture::new(1);
    let endpoint = f.context(0, 20).remote_endpoint;
    let floor = |f: &Fixture| f.store.signup_work_floor(&endpoint, f.clock).unwrap();
    assert_eq!(floor(&f), 0);
    // A launch day's hour asks nothing more.
    fill_signup_hour(&f, 1_000);
    assert_eq!(floor(&f), 0);
    fill_signup_hour(&f, 1_024);
    assert_eq!(floor(&f), 4);
    fill_signup_hour(&f, 2_048);
    assert_eq!(floor(&f), 8);
    fill_signup_hour(&f, 1_000_000);
    assert_eq!(floor(&f), crate::work_floor::SIGNUP_LOAD_MAX_BITS);

    let context = f.context(0, 20);
    let unworked = work_signup(&f, 3, 21);
    assert!(matches!(
        f.store
            .signup(&context, &unworked, &f.service, options(21), f.clock),
        Err(StoreError::WorkRequired)
    ));
    // Solving 14 bits in a unit test is too slow; 120 signups this hour
    // ask 4 bits, and the store-wide total today is past 1,000 all the same.
    fill_signup_hour(&f, 120);
    let worked = work_signup_bits(&f, 3, 22, 4);
    f.store
        .signup(&context, &worked, &f.service, options(22), f.clock)
        .unwrap()
        .into_outcome();
}

/// No lifetime enrollment cap: a store that enrolled 100,000 still admits
/// (the old counter row is simply ignored). Only real capacity refuses, with
/// its own STORE_FULL code.
#[test]
fn no_lifetime_cap_and_full_only_on_capacity() {
    let mut f = Fixture::new(1);
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::put(
                    tx,
                    schema::SIGNUP_COUNTS,
                    b"enrolled",
                    &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                        bucket: 0,
                        count: 100_000,
                        ext: Default::default(),
                    },
                )
            })
            .unwrap()
            .into_outcome();
    }
    let context = f.context(0, 20);
    f.store
        .signup(
            &context,
            &work_signup(&f, 3, 21),
            &f.service,
            options(21),
            f.clock,
        )
        .unwrap()
        .into_outcome();
    // Capacity is real bytes: past the control budget's pressure line no
    // new allocation is admitted.
    let budget = f.store.config.control_bytes;
    f.store.config.control_bytes = f.store.read(crate::counters::global).unwrap().control_bytes;
    assert!(matches!(
        f.store.signup(
            &context,
            &work_signup(&f, 4, 22),
            &f.service,
            options(22),
            f.clock
        ),
        Err(StoreError::Full)
    ));
    f.store.config.control_bytes = budget;
    // A second signup from this endpoint today, so it pays the repeat bits.
    let repeat = work_signup_bits(&f, 4, 23, crate::work_floor::REPEAT_SIGNUP_BITS);
    f.store
        .signup(&context, &repeat, &f.service, options(23), f.clock)
        .unwrap()
        .into_outcome();
    assert_eq!(
        StoreError::Full.code(),
        hub_core::mailbox::error::STORE_FULL
    );
    assert_ne!(StoreError::Full.code(), StoreError::RetryLater.code());
}

/// An allocation certified under the old 4,128-grant default renews to the
/// store's current default, and until it does the store already accepts the
/// current default's grant count.
#[test]
fn an_older_certificate_renews_to_the_current_default() {
    let f = Fixture::new(1);
    let config = f.store.config().clone();
    let mut old = config.initial_plan();
    old.max_grants = 4_128;
    let signup = SignupRequest {
        allocation: hub_core::mailbox::ids::AllocationId::from_bytes([1; 32]),
        recovery_key: [2; 32],
        recovery_encryption_key: [3; 32],
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let renewed = approved_plan(&signup, Some(&old), &config).unwrap();
    assert_eq!(
        usize::from(renewed.max_grants),
        hub_core::mailbox::grants::MAX_ACTIVE_GRANTS
    );
    assert!(renewed == config.initial_plan());
    // A request alone still never raises it past the baseline.
    let mut larger = config.initial_plan();
    larger.authority_max_snapshots += 1;
    let mut asking = signup.clone();
    asking.requested_plan = Some(CanonicalBytes::from_value(&larger).unwrap());
    assert!(matches!(
        approved_plan(&asking, Some(&old), &config),
        Err(StoreError::Quota)
    ));
    assert_eq!(
        f.store.grant_ceiling(&old),
        u32::try_from(hub_core::mailbox::grants::MAX_ACTIVE_GRANTS).unwrap()
    );
}

/// However load, repeats and the rest add up, a signup never asks more than
/// 14 bits.
#[test]
fn signup_work_is_clamped_to_fourteen_bits() {
    let f = Fixture::new(1);
    let endpoint = f.context(0, 20).remote_endpoint;
    fill_signup_hour(&f, 1_000_000);
    let day = f.clock.wall_ms / crate::work_floor::DAY_MS;
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::put(
                    tx,
                    schema::SIGNUP_COUNTS,
                    &crate::work_floor::counter_key(0xa2, day, &[&endpoint]),
                    &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                        bucket: day,
                        count: 1,
                        ext: Default::default(),
                    },
                )
            })
            .unwrap()
            .into_outcome();
    }
    assert_eq!(
        f.store.signup_work_floor(&endpoint, f.clock).unwrap(),
        crate::work_floor::SIGNUP_MAX_BITS
    );
}

/// Decision 2026-11-29: a PUBLIC mailbox always asks signup work (the
/// reference profile never asks zero) and asks more as it fills; a PRIVATE
/// one admits only its allowlisted owners and asks none.
#[test]
fn a_public_mailbox_always_asks_signup_work_and_a_private_one_never() {
    let reference = crate::StoreConfig::reference(
        hub_core::mailbox::ids::StoreId::from_bytes([1; 16]),
        f_key(),
        f_key(),
    );
    assert!(reference.is_public());
    assert_eq!(
        reference.signup_min_bits,
        crate::work_floor::SIGNUP_MIN_BITS
    );
    let endpoint = [7; 32];
    let mut quiet = Fixture::new(1);
    quiet.store.config.signup_min_bits = crate::work_floor::SIGNUP_MIN_BITS;
    assert_eq!(
        quiet
            .store
            .signup_work_floor(&endpoint, quiet.clock)
            .unwrap(),
        crate::work_floor::SIGNUP_MIN_BITS
    );
    let context = quiet.context(0, 20);
    assert!(matches!(
        quiet.store.signup(
            &context,
            &work_signup(&quiet, 3, 21),
            &quiet.service,
            options(21),
            quiet.clock
        ),
        Err(StoreError::WorkRequired)
    ));
    let mut full = Fixture::new(1);
    full.store.config.signup_min_bits = crate::work_floor::SIGNUP_MIN_BITS;
    // Its fullest budget at 55 %: 10 bits.
    full.store.config.control_bytes = full
        .store
        .read(crate::counters::global)
        .unwrap()
        .control_bytes
        * 100
        / 55;
    assert_eq!(
        full.store.signup_work_floor(&endpoint, full.clock).unwrap(),
        10
    );
    struct Entropy;
    impl hub_crypto::EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> std::result::Result<(), hub_crypto::EntropyError> {
            bytes.fill(93);
            Ok(())
        }
    }
    let owner = hub_crypto::AccountMnemonic::generate(&mut Entropy)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let mut private = Fixture::private(1, &owner);
    private.store.config.signup_min_bits = crate::work_floor::SIGNUP_MIN_BITS;
    assert_eq!(
        private
            .store
            .signup_work_floor(&endpoint, private.clock)
            .unwrap(),
        0
    );
}

fn f_key() -> hub_core::wire::Ed25519PublicKey {
    hub_crypto::mailbox::MailboxSigningKey::from_seed([80; 32].into()).public_key()
}

/// Decision 2026-11-29: a signup wave (a five-minute window far above
/// the hour's baseline) adds bits on top of the load and fill terms, and the
/// term decays one bit per window once the wave passes.
#[test]
fn a_signup_wave_raises_work_and_decays_slowly() {
    let f = Fixture::new(1);
    let window = f.clock.wall_ms / crate::work_floor::WINDOW_MS;
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::put(
                    tx,
                    schema::SIGNUP_COUNTS,
                    &crate::work_floor::wave_key(window),
                    &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                        bucket: window,
                        count: 2_000,
                        ext: Default::default(),
                    },
                )
            })
            .unwrap()
            .into_outcome();
    }
    let at = |windows: u64| crate::ClockSample {
        wall_ms: f.clock.wall_ms + windows * crate::work_floor::WINDOW_MS,
        monotonic_ms: f.clock.monotonic_ms + windows * crate::work_floor::WINDOW_MS,
    };
    let wave = |sample: crate::ClockSample| {
        let now = sample.wall_ms;
        crate::work_floor::wave_bits(&f.store.ledger.begin_read().unwrap(), now).unwrap()
    };
    // 2,000 signups against the 200-signup floor of a quiet hour: ten times, 6 bits.
    assert_eq!(wave(at(0)), 6);
    assert_eq!(wave(at(1)), 5);
    assert_eq!(wave(at(5)), 1);
    assert_eq!(wave(at(6)), 0);
    let endpoint = [7; 32];
    let mut quiet = f;
    quiet.store.config.signup_min_bits = crate::work_floor::SIGNUP_MIN_BITS;
    assert_eq!(
        quiet
            .store
            .signup_work_floor(&endpoint, quiet.clock)
            .unwrap(),
        crate::work_floor::SIGNUP_LOAD_MAX_BITS,
        "a wave never asks more than a slow phone solves"
    );
}

/// MBX-13: 64 signups in one five-minute window on a quiet store used to lift
/// the next newcomer's floor past the phone-friendly ceiling (the wave term
/// was added after the clamp), past what a 120 s offer allows on one core.
#[test]
fn a_signup_burst_never_lifts_the_floor_past_the_phone_ceiling() {
    use hub_core::mailbox::storage_types::control_rows::ControlCounter;
    let mut f = Fixture::new(1);
    f.store.config.signup_min_bits = crate::work_floor::SIGNUP_MIN_BITS;
    let now = f.store.time(f.clock, false).unwrap();
    let window = now / crate::work_floor::WINDOW_MS;
    for count in [64, 2_000, 20_000] {
        {
            let _writer = f.store.lock_writer().unwrap();
            f.store
                .ledger_write_locked(f.clock, false, |tx, _| {
                    tables::put(
                        tx,
                        schema::SIGNUP_COUNTS,
                        &crate::work_floor::wave_key(window),
                        &ControlCounter {
                            bucket: window,
                            count,
                            ext: Default::default(),
                        },
                    )
                })
                .unwrap()
                .into_outcome();
        }
        let bits = f.store.signup_work_floor(&[7; 32], f.clock).unwrap();
        assert!(
            bits <= crate::work_floor::SIGNUP_LOAD_MAX_BITS,
            "after {count} signups a newcomer is asked for {bits} bits"
        );
        assert_eq!(
            bits > crate::work_floor::SIGNUP_MIN_BITS,
            count > 64,
            "a real wave raises the cost, a good hour does not"
        );
    }
}
