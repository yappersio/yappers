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
                writer_endpoint: fixture.context(0, 50).remote_endpoint,
                expires_at: fixture.clock.wall_ms + 120_000,
                bits: 0,
                nonce: [nonce; 16],
                signature: Ed25519Signature::from_bytes([0; 64]),
                ext: Default::default(),
            },
        )
        .unwrap();
    let proof = WorkProof {
        offer: CanonicalBytes::from_value(&offer).unwrap(),
        solution: [0; 16],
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

/// Records `items` stranger requests to the fixture's allocation in this
/// hour, as if they had come: filling the budget through requests would need
/// real Argon2 work past its first quarter (MS-4).
fn fill_public_rate(fixture: &Fixture, items: u32) {
    let mut key = vec![3];
    key.extend_from_slice(&crate::quota::Scope::Public(fixture.allocation).key());
    fixture
        .store
        .write(fixture.clock, false, |tx, now| {
            tables::put(
                tx,
                schema::RATES,
                &key,
                &hub_core::mailbox::storage_types::data_rows::RateRow {
                    window: now / 3_600_000,
                    items,
                    bytes: 0,
                    ext: Default::default(),
                },
            )
        })
        .unwrap()
        .into_outcome();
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

#[test]
fn public_rate_exhaustion_does_not_consume_invitation_capacity_or_failed_work() {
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
    fill_public_rate(&fixture, u32::from(crate::policy::PUBLIC_REQUESTS_PER_HOUR));
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &fixture.context(0, 50),
            &public(&fixture, 16, 9, 16)
        ),
        Err(StoreError::RetryLater)
    ));
    assert!(!spent(&fixture, 16));
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &fixture.context(0, 51),
            &invitation(&fixture, 17, 9, 5)
        ),
        Err(StoreError::Denied)
    ));
    for id in 20..28 {
        let reply = fixture
            .store
            .request_put(
                fixture.clock,
                &fixture.context(0, id),
                &invitation(&fixture, id, 9, 4),
            )
            .unwrap();
        assert_eq!(
            reply.outcome().state,
            hub_core::mailbox::replies::PutState::COMMITTED
        );
    }
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &fixture.context(0, 52),
            &invitation(&fixture, 28, 9, 4)
        ),
        Err(StoreError::Quota)
    ));
    let usage = fixture
        .store
        .read(|tx| counters::allocation_usage(tx, fixture.allocation))
        .unwrap();
    // One stranger request was admitted; the rest of the hour's budget was
    // filled as rate rows (`fill_public_rate`).
    assert_eq!(usage.request_public_items, 1);
    assert_eq!(usage.request_invitation_items, 8);
    assert_eq!(usage.resident_items, 0);
}

/// MS-4: once half a target's stranger budget is used, a request with a free
/// (0-bit) offer is refused for work, and nothing is spent.
#[test]
fn a_filling_stranger_budget_costs_work() {
    let fixture = Fixture::new(1);
    install(&fixture, &policy(&fixture, 9, true), 1);
    fill_public_rate(
        &fixture,
        u32::from(crate::policy::PUBLIC_REQUESTS_PER_HOUR) / 2,
    );
    assert_eq!(
        fixture
            .store
            .request_work_floor(policy(&fixture, 9, true).entry_id, fixture.clock)
            .unwrap(),
        8
    );
    assert!(matches!(
        fixture.store.request_put(
            fixture.clock,
            &fixture.context(0, 20),
            &public(&fixture, 20, 9, 20)
        ),
        Err(StoreError::WorkRequired)
    ));
    assert!(!spent(&fixture, 20));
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
