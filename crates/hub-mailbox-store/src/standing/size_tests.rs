//! Owner direction: measure what an empty allocation really costs on disk.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use crate::{RequestContext, signup::SignupOptions, test_support::Fixture};
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    mailbox::{
        ops::FrameKind,
        provisioning::{RootSlotRoster, RosterSlot, SignupRequest},
        requests::{ControlMutation, Describe},
    },
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::{MailboxRootSecrets, MailboxSigningKey, slot_id};

/// Signs up and installs one more allocation with one device.
fn enroll(f: &Fixture, n: u16) {
    // One signup per wave window, so the signup-wave term stays quiet.
    let offset = u64::from(n) * crate::work_floor::WINDOW_MS;
    let clock = crate::ClockSample {
        wall_ms: f.clock.wall_ms + offset,
        monotonic_ms: f.clock.monotonic_ms + offset,
    };
    let store_id = f.store.config().store_id;
    let mut seed = [7; 64];
    seed[..2].copy_from_slice(&n.to_be_bytes());
    let recovery = MailboxRootSecrets::derive(&seed, store_id).unwrap();
    let mut context = RequestContext {
        exporter: [9; 32],
        request_id: [1; 16],
        remote_endpoint: [0; 32],
    };
    context.remote_endpoint[..2].copy_from_slice(&n.to_be_bytes());
    context.remote_endpoint[2] = 1;
    let body = SignupRequest {
        allocation: recovery.allocation(),
        recovery_key: recovery.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: recovery.recovery_encryption().public_key().into_bytes(),
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let signup = recovery
        .recovery_signing()
        .sign_signup_describe(
            Describe {
                signup: Some(CanonicalBytes::from_value(&body).unwrap()),
                ext: Default::default(),
            },
            &context.exporter,
            &context.request_id,
        )
        .unwrap();
    let mut certificate_id = [3; 16];
    certificate_id[..2].copy_from_slice(&n.to_be_bytes());
    let certificate = f
        .store
        .signup(
            &context,
            &signup,
            &f.service,
            SignupOptions {
                certificate_id,
                require_work: false,
            },
            clock,
        )
        .unwrap()
        .into_outcome();
    let mut key_seed = [8; 32];
    key_seed[..2].copy_from_slice(&n.to_be_bytes());
    let key = MailboxSigningKey::from_seed(key_seed.into());
    let slot = slot_id(key.public_key(), store_id).unwrap();
    let roster = recovery
        .recovery_signing()
        .sign_root_slot_roster(
            f.service.public_key(),
            RootSlotRoster {
                store_id,
                allocation: recovery.allocation(),
                recovery_key: certificate.recovery_key,
                recovery_encryption_key: certificate.recovery_encryption_key,
                plan: CanonicalBytes::from_value(&certificate.plan.decode().unwrap()).unwrap(),
                certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                revision: 1,
                epoch: 1,
                slots: BoundedVec::new(vec![
                    CanonicalBytes::from_value(&RosterSlot {
                        slot,
                        slot_key: key.public_key().into_bytes(),
                        pending: false,
                        activation_rule: None,
                        ext: Default::default(),
                    })
                    .unwrap(),
                ])
                .unwrap(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let mut install = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: slot,
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    context.request_id = [2; 16];
    install.signature = key
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::ALLOCATE.code(),
            &install.unsigned_bytes().unwrap(),
        )
        .unwrap();
    f.store
        .allocate(&context, &install, clock)
        .unwrap()
        .into_outcome();
}

fn on_disk(f: &Fixture) -> u64 {
    let size = |path: std::path::PathBuf| std::fs::metadata(path).unwrap().len();
    size(f.message_path()) + size(f.ledger_path())
}

/// Measures the real file growth of empty allocations (roster, one slot,
/// usage and standing rows, certificate and admission binding, indexes) and
/// the control bytes each is charged; prints both for the report. Ignored by
/// default: it signs up 1,000 allocations.
#[test]
#[ignore = "measurement; run on demand"]
fn measure_empty_allocations() {
    const COUNT: u16 = 1_000;
    let f = Fixture::new(1);
    for n in 0..20 {
        enroll(&f, n);
    }
    let before = on_disk(&f);
    for n in 20..20 + COUNT {
        enroll(&f, n);
    }
    let after = on_disk(&f);
    let global = f.store.read(crate::counters::global).unwrap();
    let per = (after - before) / u64::from(COUNT);
    let charged = crate::slots::control_charge_of_empty();
    eprintln!(
        "EMPTY-ALLOCATION: {COUNT} allocations, {per} bytes on disk each, \
         {charged} control bytes charged each, 1M = {} MiB on disk, \
         {} allocations installed",
        per * 1_000_000 / (1024 * 1024),
        global.allocations
    );
    assert_eq!(u64::from(global.allocations), u64::from(COUNT) + 21);
}

/// Empty allocations are bounded by real bytes: the control budget an empty
/// allocation is charged against stops new ones at its pressure line, long
/// before the labelled sanity bound on their number.
#[test]
fn empty_allocations_are_bounded_by_bytes_before_the_sanity_bound() {
    let f = Fixture::new(1);
    let budget = f.store.config().control_bytes;
    let charged = crate::slots::control_charge_of_empty();
    let admitted = budget / 100 * crate::fair::PRESSURE_PERCENT / charged;
    assert!(admitted < u64::from(crate::config::MAX_ALLOCATIONS));
    eprintln!("EMPTY-ALLOCATION: the reference control budget admits {admitted} empty allocations");
}
