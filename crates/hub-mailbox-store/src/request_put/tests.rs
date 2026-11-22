//! Real public/invitation transactions prove work spend atomicity and pool isolation.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use crate::{
    StoreError, counters,
    records::fixtures::{publication, publish},
    schema, tables,
    test_support::Fixture,
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox::{
        copy::{Copy, CopyHeader, SizeClass, Wake},
        ids::{CopyId, GrantId},
        records::{RecordKind, RecoveryEnabled, RequestPolicy},
        request::{RequestBootstrap, RequestEntry},
        requests::RequestPut,
        work::{Admission, AdmissionKind, WorkOffer, WorkProof},
    },
    wire::Ed25519Signature,
};

fn policy(fixture: &Fixture, entry: u8, enabled: bool) -> RequestPolicy {
    RequestPolicy {
        entry_id: hub_core::mailbox::allocation_binding::request_entry_id(
            fixture.allocation,
            &[entry; 32],
        )
        .unwrap(),
        bootstrap: CanonicalBytes::from_value(&RequestBootstrap {
            epoch: 1,
            request_key: [2; 32],
            copy_key: [3; 32],
            entries: BoundedVec::new(vec![
                CanonicalBytes::from_value(&RequestEntry {
                    store_id: fixture.store.config().store_id,
                    entry_id: hub_core::mailbox::allocation_binding::request_entry_id(
                        fixture.allocation,
                        &[entry; 32],
                    )
                    .unwrap(),
                    ext: Default::default(),
                })
                .unwrap(),
            ])
            .unwrap(),
            invitation_token: [4; 32],
            authority_access_hash: [5; 32],
            root_signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        })
        .unwrap(),
        enabled: if enabled {
            RecoveryEnabled::ENABLED
        } else {
            RecoveryEnabled::DISABLED
        },
        stranger_per_hour: 6,
        invitation_per_hour: 32,
        ext: hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new([entry; 32]),
    }
}

fn install(fixture: &Fixture, policy: &RequestPolicy, revision: u8) {
    let previous = if revision == 1 {
        None
    } else {
        Some([revision - 1; 32])
    };
    publish(
        fixture,
        &publication(
            fixture,
            RecordKind::REQUEST_POLICY,
            revision,
            u64::from(revision),
            previous,
            &[encode_canonical_body(policy).unwrap()],
        ),
    );
}

fn request_copy(fixture: &Fixture, id: u8, entry: u8) -> Copy {
    Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes([id; 32]),
            grant_id: GrantId::from_bytes(
                hub_core::mailbox::allocation_binding::request_entry_id(
                    fixture.allocation,
                    &[entry; 32],
                )
                .unwrap(),
            ),
            epoch: 1,
            not_after: fixture.clock.wall_ms + 3_600_000,
            wake: Wake::MESSAGE,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [3; 32],
        ciphertext: BoundedBytes::new(vec![id; 4096]).unwrap(),
        ext: Default::default(),
    }
}

fn invitation(fixture: &Fixture, id: u8, entry: u8, token: u8) -> RequestPut {
    RequestPut {
        copy: CanonicalBytes::from_value(&request_copy(fixture, id, entry)).unwrap(),
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::INVITATION,
            payload: BoundedBytes::new(vec![token; 32]).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    }
}

fn public(fixture: &Fixture, id: u8, entry: u8, nonce: u8) -> RequestPut {
    public_from(
        fixture,
        id,
        entry,
        nonce,
        fixture.context(0, 50).remote_endpoint,
        0,
    )
}

/// A public request from `requester` whose offer asks `bits`, solved for real.
fn public_from(
    fixture: &Fixture,
    id: u8,
    entry: u8,
    nonce: u8,
    requester: [u8; 32],
    bits: u8,
) -> RequestPut {
    let copy = CanonicalBytes::from_value(&request_copy(fixture, id, entry)).unwrap();
    let binding = hub_crypto::mailbox::request_work_binding(copy.as_bytes()).unwrap();
    let challenge = binding.challenge();
    let offer = fixture
        .endpoint
        .sign_work_offer(
            fixture.store.config().store_id,
            fixture.endpoint.public_key(),
            WorkOffer {
                purpose: challenge.purpose,
                entry_id: challenge.entry_id,
                subject: challenge.subject,
                body_hash: challenge.body_hash,
                writer_endpoint: requester,
                expires_at: fixture.clock.wall_ms + 120_000,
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
        let challenge = hub_crypto::work::mailbox_work_challenge(
            fixture.store.config().store_id,
            offer.as_bytes(),
        );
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
    let proof = WorkProof {
        offer,
        solution,
        ext: Default::default(),
    };
    RequestPut {
        copy,
        admission: CanonicalBytes::from_value(&Admission {
            kind: AdmissionKind::WORK,
            payload: BoundedBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
            ext: Default::default(),
        })
        .unwrap(),
        ext: Default::default(),
    }
}

/// Records `items` public requests from `requester` to the fixture's
/// allocation in this hour, as if they had come (the requester's own pair
/// budget and its store-wide volume); real requests past the first few
/// would need real Argon2 work (MS-4).
fn fill_requester(fixture: &Fixture, requester: [u8; 32], items: u32) {
    fixture
        .store
        .write(fixture.clock, false, |tx, now| {
            for _ in 0..items {
                crate::work_floor::take_request(
                    tx,
                    crate::work_floor::Stranger {
                        target: fixture.allocation,
                        requester: &requester,
                        per_hour: u16::MAX,
                        public: true,
                    },
                    now,
                )?;
            }
            Ok(())
        })
        .unwrap()
        .into_outcome();
}

/// A context of the requester `[byte; 32]`.
fn requester(fixture: &Fixture, byte: u8, request: u8) -> crate::RequestContext {
    let mut context = fixture.context(0, request);
    context.remote_endpoint = [byte; 32];
    context
}

fn spent(fixture: &Fixture, nonce: u8) -> bool {
    let key = [
        fixture.store.config().store_id.as_bytes().as_slice(),
        &[nonce; 16],
    ]
    .concat();
    fixture
        .store
        .read(|tx| Ok(tables::raw_get(tx, schema::SPENT_WORK, &key)?.is_some()))
        .unwrap()
}

#[test]
fn refused_admission_leaves_nonce_and_rates_unspent_then_retry_commits_once() {
    let mut fixture = Fixture::with_config(1, |config| config.terminal_entries = 0);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let request = public(&fixture, 10, 9, 30);
    assert!(matches!(
        fixture
            .store
            .request_put(fixture.clock, &fixture.context(0, 50), &request),
        Err(StoreError::Full)
    ));
    assert!(!spent(&fixture, 30));
    let before = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(before.request_public_items, 0);
    fixture.store.config.terminal_entries = 100;
    let accepted = fixture
        .store
        .request_put(fixture.clock, &fixture.context(0, 51), &request)
        .unwrap();
    assert_eq!(
        accepted.outcome().state,
        hub_core::mailbox::replies::PutState::COMMITTED
    );
    assert!(spent(&fixture, 30));
    let mut retry = request.clone();
    retry.admission = invitation(&fixture, 10, 9, 0).admission;
    let duplicate = fixture
        .store
        .request_put(fixture.clock, &fixture.context(0, 52), &retry)
        .unwrap();
    assert_eq!(duplicate.outcome().state, accepted.outcome().state);
    let after = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(after.request_public_items, 1);
    assert_eq!(after.request_invitation_items, 0);
    let second = public(&fixture, 11, 9, 30);
    assert!(matches!(
        fixture
            .store
            .request_put(fixture.clock, &fixture.context(0, 53), &second),
        Err(StoreError::Denied)
    ));
}

#[test]
fn spent_nonce_and_accepted_copy_survive_reopen() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let request = public(&fixture, 10, 9, 31);
    let accepted = fixture
        .store
        .request_put(fixture.clock, &fixture.context(0, 50), &request)
        .unwrap();
    assert_eq!(
        accepted.outcome().state,
        hub_core::mailbox::replies::PutState::COMMITTED
    );
    let fixture = fixture.reopen();
    assert!(spent(&fixture, 31));
    let duplicate = fixture
        .store
        .request_put(fixture.clock, &fixture.context(0, 51), &request)
        .unwrap();
    assert_eq!(duplicate.outcome().state, accepted.outcome().state);
    let conflicting_nonce = public(&fixture, 11, 9, 31);
    assert!(matches!(
        fixture
            .store
            .request_put(fixture.clock, &fixture.context(0, 52), &conflicting_nonce),
        Err(StoreError::Denied)
    ));
}

/// A spent hourly budget is one requester's own: it refuses that requester,
/// leaves another requester and the invitation pool untouched, and spends
/// no work.
#[test]
fn public_budget_exhaustion_is_per_requester_and_spares_invitations() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let reply = fixture
        .store
        .request_put(
            fixture.clock,
            &fixture.context(0, 10),
            &public(&fixture, 10, 9, 10),
        )
        .unwrap();
    assert_eq!(
        reply.outcome().state,
        hub_core::mailbox::replies::PutState::COMMITTED
    );
    fill_requester(&fixture, fixture.context(0, 50).remote_endpoint, 5);
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &fixture.context(0, 50),
            &public(&fixture, 16, 9, 16)
        ),
        Err(StoreError::RetryLater)
    ));
    assert!(!spent(&fixture, 16));
    let other = fixture
        .store
        .request_put(
            fixture.clock,
            &requester(&fixture, 7, 51),
            &public_from(&fixture, 11, 9, 11, [7; 32], 0),
        )
        .unwrap();
    assert_eq!(
        other.outcome().state,
        hub_core::mailbox::replies::PutState::COMMITTED
    );
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &fixture.context(0, 52),
            &invitation(&fixture, 17, 9, 5)
        ),
        Err(StoreError::Denied)
    ));
    let pool = u8::try_from(crate::policy::INVITATION_POOL_ITEMS).unwrap();
    for id in 20..20 + pool {
        let reply = fixture
            .store
            .request_put(
                fixture.clock,
                &requester(&fixture, id, id),
                &invitation(&fixture, id, 9, 4),
            )
            .unwrap();
        assert_eq!(
            reply.outcome().state,
            hub_core::mailbox::replies::PutState::COMMITTED
        );
    }
    // The unread invitation pool is storage, not a rate: it holds 64.
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &requester(&fixture, 200, 53),
            &invitation(&fixture, 200, 9, 4)
        ),
        Err(StoreError::Quota)
    ));
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.request_public_items, 2);
    assert_eq!(
        u32::from(usage.request_invitation_items),
        crate::policy::INVITATION_POOL_ITEMS
    );
    assert_eq!(usage.resident_items, 0);
}

/// Writes a store-wide counter row for `sender` directly.
fn set_sender_row(fixture: &Fixture, tag: u8, sender: [u8; 32], bucket: u64, count: u32) {
    let key = if tag == crate::work_floor::SENDER_AGE {
        [&[tag][..], &sender].concat()
    } else {
        crate::work_floor::counter_key(tag, bucket, &[&sender])
    };
    fixture
        .store
        .write(fixture.clock, false, |tx, _| {
            tables::put(
                tx,
                schema::RATES,
                &key,
                &hub_core::mailbox::storage_types::control_rows::ControlCounter {
                    bucket,
                    count,
                    ext: Default::default(),
                },
            )
        })
        .unwrap()
        .into_outcome();
}

/// Owner decision 2026-11-22: the budget sits on the sender. A sender past
/// its free share pays rising work it solves itself, up to the wire ceiling,
/// and stops at 200 an hour; a quiet sender to the same target pays nothing.
#[test]
fn a_spamming_sender_pays_rising_work_while_others_stay_free() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let entry = policy(&fixture, 9, true).entry_id;
    let floor = |sender: [u8; 32]| {
        fixture
            .store
            .request_work_floor(entry, &sender, fixture.clock)
            .unwrap()
    };
    let hour = fixture.clock.wall_ms / crate::work_floor::HOUR_MS;
    let spammer = [7; 32];
    // A fresh sender's free share is 20 an hour.
    set_sender_row(&fixture, 0xb1, spammer, hour, 19);
    assert_eq!(floor(spammer), 0);
    set_sender_row(&fixture, 0xb1, spammer, hour, 20);
    assert_eq!(floor(spammer), 8);
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &requester(&fixture, 7, 20),
            &public_from(&fixture, 20, 9, 20, spammer, 0)
        ),
        Err(StoreError::WorkRequired)
    ));
    assert!(!spent(&fixture, 20));
    fixture
        .store
        .request_put(
            fixture.clock,
            &requester(&fixture, 7, 21),
            &public_from(&fixture, 21, 9, 21, spammer, 8),
        )
        .unwrap()
        .into_outcome();
    set_sender_row(&fixture, 0xb1, spammer, hour, 80);
    assert_eq!(floor(spammer), 12);
    set_sender_row(&fixture, 0xb1, spammer, hour, 1_000_000);
    assert_eq!(floor(spammer), crate::work_floor::MAX_BITS);
    set_sender_row(
        &fixture,
        0xb1,
        spammer,
        hour,
        crate::work_floor::SENDER_REQUESTS_PER_HOUR,
    );
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &requester(&fixture, 7, 22),
            &public_from(&fixture, 22, 9, 22, spammer, 0)
        ),
        Err(StoreError::RetryLater)
    ));
    // The target has no budget of its own: a quiet sender pays nothing.
    let quiet = [8; 32];
    assert_eq!(floor(quiet), 0);
    fixture
        .store
        .request_put(
            fixture.clock,
            &requester(&fixture, 8, 23),
            &public_from(&fixture, 23, 9, 23, quiet, 0),
        )
        .unwrap()
        .into_outcome();
}

/// Sybil resistance: an endpoint first seen days ago earns a larger free
/// share than a brand-new one, which still gets a fair 20 an hour.
#[test]
fn an_older_sender_earns_a_larger_free_share() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let entry = policy(&fixture, 9, true).entry_id;
    let floor = |sender: [u8; 32]| {
        fixture
            .store
            .request_work_floor(entry, &sender, fixture.clock)
            .unwrap()
    };
    let (hour, today) = (
        fixture.clock.wall_ms / crate::work_floor::HOUR_MS,
        fixture.clock.wall_ms / crate::work_floor::DAY_MS,
    );
    let (fresh, old) = ([7; 32], [8; 32]);
    set_sender_row(&fixture, 0xb1, fresh, hour, 30);
    set_sender_row(&fixture, 0xb1, old, hour, 30);
    let last = u32::try_from(today).unwrap();
    set_sender_row(
        &fixture,
        crate::work_floor::SENDER_AGE,
        old,
        today - 5,
        last,
    );
    assert_eq!(floor(fresh), 8);
    assert_eq!(floor(old), 0, "five days old: 70 free an hour");
    set_sender_row(
        &fixture,
        crate::work_floor::SENDER_AGE,
        old,
        today - 365,
        last,
    );
    set_sender_row(&fixture, 0xb1, old, hour, 99);
    assert_eq!(floor(old), 0, "the share stops growing at 100");
    set_sender_row(&fixture, 0xb1, old, hour, 100);
    assert_eq!(floor(old), 8);
    // An admitted request records a fresh sender's first day.
    fixture
        .store
        .request_put(
            fixture.clock,
            &requester(&fixture, 9, 20),
            &public_from(&fixture, 20, 9, 20, [9; 32], 0),
        )
        .unwrap()
        .into_outcome();
    let age = fixture
        .store
        .read(|tx| {
            tables::get::<hub_core::mailbox::storage_types::control_rows::ControlCounter>(
                tx,
                schema::RATES,
                &[&[crate::work_floor::SENDER_AGE][..], &[9; 32]].concat(),
            )
        })
        .unwrap()
        .unwrap();
    assert_eq!((age.bucket, u64::from(age.count)), (today, today));
}

/// The owner's case: a popular person. Many distinct senders in one hour
/// all get through for free, well past the old shared 6 an hour and 24
/// unread; a target has no request budget of its own.
#[test]
fn many_senders_to_one_target_all_get_through() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let entry = policy(&fixture, 9, true).entry_id;
    for byte in 100..160_u8 {
        assert_eq!(
            fixture
                .store
                .request_work_floor(entry, &[byte; 32], fixture.clock)
                .unwrap(),
            0
        );
        let reply = fixture
            .store
            .request_put(
                fixture.clock,
                &requester(&fixture, byte, byte),
                &public_from(&fixture, byte, 9, byte, [byte; 32], 0),
            )
            .unwrap();
        assert_eq!(
            reply.outcome().state,
            hub_core::mailbox::replies::PutState::COMMITTED
        );
    }
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.request_public_items, 60);
}

#[test]
fn policy_rotation_and_disable_deny_old_authority_without_deleting_custody() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    let request = invitation(&fixture, 10, 9, 4);
    let accepted = fixture
        .store
        .request_put(fixture.clock, &fixture.context(0, 50), &request)
        .unwrap();
    assert_eq!(
        accepted.outcome().state,
        hub_core::mailbox::replies::PutState::COMMITTED
    );
    install(&fixture, &policy(&fixture, 8, true), 2);
    assert!(matches!(
        fixture
            .store
            .request_put(fixture.clock, &fixture.context(0, 51), &request),
        Err(StoreError::Denied)
    ));
    let rotated = invitation(&fixture, 11, 8, 4);
    let new_entry = fixture
        .store
        .request_put(fixture.clock, &fixture.context(0, 52), &rotated)
        .unwrap();
    assert_eq!(new_entry.outcome().state, accepted.outcome().state);
    install(&fixture, &policy(&fixture, 8, false), 3);
    assert!(matches!(
        fixture
            .store
            .request_put(fixture.clock, &fixture.context(0, 53), &rotated),
        Err(StoreError::Denied)
    ));
    assert!(
        fixture
            .store
            .read(|tx| Ok(tables::raw_get(tx, schema::COPY_BODIES, &[10; 32])?.is_some()))
            .unwrap()
    );
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.request_invitation_items, 2);
}

mod work_pool;

mod binding;

#[test]
fn request_wakes_reject_calls_at_canonical_and_store_boundaries() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    for (id, wake) in [(10, Wake::CALL), (11, Wake::MESSAGE), (12, Wake::NONE)] {
        let mut request = invitation(&fixture, id, 9, 4);
        let mut copy = request.copy.decode().unwrap();
        let mut header = copy.header.decode().unwrap();
        header.wake = wake;
        copy.header = CanonicalBytes::from_value(&header).unwrap();
        request.copy = CanonicalBytes::from_value(&copy).unwrap();
        assert_eq!(encode_canonical_body(&request).is_ok(), wake != Wake::CALL);
        let result = fixture
            .store
            .request_put(fixture.clock, &fixture.context(0, id), &request);
        if wake == Wake::CALL {
            assert!(matches!(result, Err(StoreError::Denied)));
            assert!(matches!(
                fixture.store.request_put_verified(
                    fixture.clock,
                    &fixture.context(0, id),
                    &request,
                    None,
                ),
                Err(StoreError::Denied)
            ));
        } else {
            assert!(result.is_ok());
        }
    }
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    assert_eq!(usage.request_invitation_items, 2);
}
