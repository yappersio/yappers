//! Never-activated enrollments and past cost counters are reclaimed by maintenance.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::{RequestContext, SignupOptions, StoreError, test_support::Fixture};
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{provisioning::SignupRequest, requests::Describe},
    wire::Ed25519Signature,
};
use hub_crypto::mailbox::MailboxRootSecrets;

const DAY: u64 = work_floor::DAY_MS;

/// A fresh, unworked signup of the seed `seed` from the endpoint `[endpoint; 32]`.
pub(crate) fn plain_signup(
    f: &Fixture,
    seed: u8,
    endpoint: u8,
) -> crate::Result<(AllocationId, AllocationCertificate)> {
    let root = MailboxRootSecrets::derive(&[seed; 64], f.store.config().store_id).unwrap();
    let context = RequestContext {
        exporter: [endpoint; 32],
        request_id: [seed; 16],
        remote_endpoint: [endpoint; 32],
    };
    let signup = SignupRequest {
        allocation: root.allocation(),
        recovery_key: root.recovery_signing().public_key().into_bytes(),
        recovery_encryption_key: root.recovery_encryption().public_key().into_bytes(),
        requested_plan: None,
        work: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let request = root
        .recovery_signing()
        .sign_signup_describe(
            Describe {
                signup: Some(CanonicalBytes::from_value(&signup).unwrap()),
                ext: Default::default(),
            },
            &context.exporter,
            &context.request_id,
        )
        .unwrap();
    let certificate = f
        .store
        .signup(
            &context,
            &request,
            &f.service,
            SignupOptions {
                certificate_id: [seed; 16],
                require_work: false,
            },
            f.clock,
        )?
        .into_outcome();
    Ok((root.allocation(), certificate))
}

fn certified(f: &Fixture, allocation: AllocationId) -> bool {
    let tx = f.store.ledger.begin_read().unwrap();
    let certificate = tables::raw_get(&tx, schema::CERTIFICATES, allocation.as_bytes()).unwrap();
    let binding = tables::raw_get(&tx, schema::ADMISSION_LEDGER, allocation.as_bytes()).unwrap();
    assert_eq!(certificate.is_some(), binding.is_some());
    certificate.is_some()
}

fn signup_rows(f: &Fixture) -> usize {
    let tx = f.store.ledger.begin_read().unwrap();
    tables::scan_prefix(&tx, schema::SIGNUP_COUNTS, &[], None, 10_000, 1 << 20)
        .unwrap()
        .len()
}

fn advance(f: &mut Fixture, ms: u64) {
    f.clock.wall_ms += ms;
    f.clock.monotonic_ms += ms;
}

#[test]
fn an_unactivated_signup_is_reclaimed_after_seven_days_and_an_active_one_kept() {
    let mut f = Fixture::new(1);
    let (orphan, _) = plain_signup(&f, 3, 7).unwrap();
    assert!(certified(&f, orphan));
    assert!(certified(&f, f.allocation));
    // Both enrollments, the two endpoints' days and the hour.
    assert_eq!(signup_rows(&f), 5);

    advance(&mut f, 6 * DAY);
    let outcome = f.store.limits_turn(f.clock).unwrap();
    // Only the past hour and days go; both enrollments wait out their week.
    assert_eq!(outcome.processed, 3);
    assert!(certified(&f, orphan));
    assert_eq!(signup_rows(&f), 2);

    advance(&mut f, 2 * DAY);
    let outcome = f.store.limits_turn(f.clock).unwrap();
    assert_eq!(outcome.processed, 2);
    assert!(!outcome.more_due_work);
    assert!(!certified(&f, orphan), "never activated: reclaimed");
    assert!(certified(&f, f.allocation), "activated: kept");
    assert_eq!(signup_rows(&f), 0);
    // Nothing is due any more, so the next turn writes nothing.
    assert_eq!(f.store.limits_turn(f.clock).unwrap().processed, 0);

    // The same seed signs up again from scratch.
    let (again, _) = plain_signup(&f, 3, 7).unwrap();
    assert_eq!(again, orphan);
    assert!(certified(&f, orphan));
}

#[test]
fn a_maintenance_turn_reclaims_through_the_expiry_phase() {
    let mut f = Fixture::new(1);
    let (orphan, _) = plain_signup(&f, 3, 7).unwrap();
    advance(&mut f, 8 * DAY);
    let mut cursor = crate::MaintenanceCursor::default();
    f.store.maintenance_turn(f.clock, &mut cursor).unwrap();
    assert!(!certified(&f, orphan));
    assert!(certified(&f, f.allocation));
}

#[test]
fn past_stranger_counters_are_swept_and_current_ones_kept() {
    let mut f = Fixture::new(1);
    let write = |f: &Fixture, hour: u64, subject: u8| {
        f.store
            .write(f.clock, false, |tx, _| {
                work_floor::take_request(
                    tx,
                    work_floor::Stranger {
                        target: f.allocation,
                        requester: &[subject; 32],
                        per_hour: 6,
                        public: true,
                    },
                    hour * work_floor::HOUR_MS,
                )
            })
            .unwrap()
            .into_outcome();
    };
    let rates = |f: &Fixture| {
        f.store
            .read(|tx| tables::scan_prefix(tx, schema::RATES, &[], None, 10_000, 1 << 20))
            .unwrap()
            .len()
    };
    // The fixture's own grant writes keep their rows.
    let baseline = rates(&f);
    let hour = f.clock.wall_ms / work_floor::HOUR_MS;
    for requester in 0..40 {
        write(&f, hour, requester);
    }
    write(&f, hour + 1, 99);
    // 40 sender, pair and day-marker rows plus one target row this hour;
    // four more next hour.
    assert_eq!(rates(&f), baseline + 125);
    advance(&mut f, work_floor::HOUR_MS);
    let first = f.store.limits_turn(f.clock).unwrap();
    // One full stranger page, plus the fixture enrollment's past hour.
    assert_eq!(first.processed, SWEEP_ROWS + 1);
    assert!(first.more_due_work);
    let second = f.store.limits_turn(f.clock).unwrap();
    assert_eq!(second.processed, 81 - SWEEP_ROWS);
    assert!(!second.more_due_work);
    // Day markers outlive the hour: one per sender, kept for a week.
    assert_eq!(rates(&f), baseline + 44);
}

/// The pre-2026-11-22 shared counters go once, in bounded turns.
#[test]
fn the_old_shared_counter_rows_are_removed_once() {
    let f = Fixture::new(1);
    let counter = hub_core::mailbox::storage_types::control_rows::ControlCounter {
        bucket: 0,
        count: 7,
        ext: Default::default(),
    };
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store
            .ledger_write_locked(f.clock, false, |tx, _| {
                tables::put(tx, schema::SIGNUP_COUNTS, b"enrolled", &counter)?;
                tables::put(tx, schema::SIGNUP_COUNTS, b"store/day", &counter)?;
                for byte in 0..100_u8 {
                    tables::put(
                        tx,
                        schema::SIGNUP_COUNTS,
                        &[b"endpoint/".as_slice(), &[byte; 32]].concat(),
                        &counter,
                    )?;
                }
                Ok(())
            })
            .unwrap()
            .into_outcome();
    }
    f.store
        .write(f.clock, false, |tx, _| {
            for scope in [3_u8, 4] {
                tables::raw_put(
                    tx,
                    schema::RATES,
                    &[&[3, scope][..], f.allocation.as_bytes()].concat(),
                    &[1],
                )?;
            }
            Ok(())
        })
        .unwrap()
        .into_outcome();
    let first = f.store.limits_turn(f.clock).unwrap();
    assert!(first.more_due_work, "102 ledger rows take two turns");
    let second = f.store.limits_turn(f.clock).unwrap();
    assert!(!second.more_due_work);
    assert_eq!(first.processed + second.processed, 104);
    assert_eq!(
        signup_rows(&f),
        3,
        "only the fixture's own current rows remain"
    );
    let legacy_rates = f
        .store
        .read(|tx| tables::scan_prefix(tx, schema::RATES, &[3, 3], None, 10, 1024))
        .unwrap();
    assert!(legacy_rates.is_empty());
    assert_eq!(f.store.limits_turn(f.clock).unwrap().processed, 0);
}

/// A reclaimed allocation's first activation re-admits it from its
/// service-signed certificate; an installed allocation never is.
#[test]
fn a_reclaimed_allocation_is_readmitted_on_first_activation() {
    let mut f = Fixture::new(1);
    let (orphan, certificate) = plain_signup(&f, 3, 7).unwrap();
    advance(&mut f, 9 * DAY);
    f.store.limits_turn(f.clock).unwrap();
    assert!(!certified(&f, orphan));
    let root = MailboxRootSecrets::derive(&[3; 64], f.store.config().store_id).unwrap();
    let roster = root
        .recovery_signing()
        .sign_root_slot_roster(
            f.service.public_key(),
            hub_core::mailbox::provisioning::RootSlotRoster {
                store_id: f.store.config().store_id,
                allocation: orphan,
                recovery_key: certificate.recovery_key,
                recovery_encryption_key: certificate.recovery_encryption_key,
                plan: certificate.plan.clone(),
                certificate: CanonicalBytes::from_value(&certificate).unwrap(),
                revision: 1,
                epoch: 1,
                slots: f.roster.slots.clone(),
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    {
        let _writer = f.store.lock_writer().unwrap();
        f.store.readmit_locked(&roster, f.clock).unwrap();
    }
    assert!(certified(&f, orphan));
    // An installed allocation whose ledger row is gone keeps refusing.
    let _writer = f.store.lock_writer().unwrap();
    assert!(matches!(
        f.store.readmit_locked(&f.roster, f.clock),
        Err(StoreError::LedgerMissing)
    ));
}
