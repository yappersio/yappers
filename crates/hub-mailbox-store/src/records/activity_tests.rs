//! Successful record traffic refreshes dormant slots, including exact publication retries.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::{
    fixtures::{publication, publish},
    policy::DAY_MS,
};
use crate::{schema, tables, test_support::Fixture};
use hub_core::mailbox::{
    inbox::Pending,
    records::RecordKind,
    requests::RecordGet,
    storage_types::slots::{SlotRecord, SlotState},
};

fn row(fixture: &Fixture) -> SlotRecord {
    fixture
        .store
        .read(|tx| {
            Ok(tables::get(
                tx,
                schema::SLOTS,
                &schema::slot_key(fixture.allocation, fixture.slots[0]),
            )?
            .unwrap())
        })
        .unwrap()
}

fn dormant(fixture: &mut Fixture) {
    for _ in 0..4 {
        fixture
            .store
            .maintain_slots(fixture.clock, fixture.allocation)
            .unwrap()
            .into_outcome();
    }
    fixture.clock.wall_ms += 15 * DAY_MS;
    fixture.clock.monotonic_ms += 15 * DAY_MS;
    fixture
        .store
        .pending(
            fixture.clock,
            &fixture.actors[1],
            &fixture.context(1, 70),
            &Pending {
                after_seq: 0,
                limit: 64,
                ext: Default::default(),
            },
        )
        .unwrap();
    for _ in 0..8 {
        fixture
            .store
            .maintain_slots(fixture.clock, fixture.allocation)
            .unwrap()
            .into_outcome();
    }
    assert_eq!(row(fixture).state, SlotState::DORMANT);
}

fn assert_recent(fixture: &Fixture) {
    let slot = row(fixture);
    assert_eq!(slot.state, SlotState::REACTIVATING);
    assert_eq!(
        u64::from(slot.last_seen_day),
        fixture.clock.wall_ms / DAY_MS
    );
    assert!(slot.backfill.is_some());
}

#[test]
fn identical_record_put_refreshes_activity_before_completed_retry_response() {
    let mut fixture = Fixture::new(2);
    let requests = publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]);
    publish(&fixture, &requests);
    dormant(&mut fixture);
    for (request_id, elapsed) in [(71, 0), (72, DAY_MS)] {
        fixture.clock.wall_ms += elapsed;
        fixture.clock.monotonic_ms += elapsed;
        let committed = fixture
            .store
            .record_put(
                fixture.clock,
                &fixture.actors[0],
                &fixture.context(0, request_id),
                &requests[0],
            )
            .unwrap();
        assert!(committed.outcome().complete);
        assert_recent(&fixture);
    }
    let fixture = fixture.reopen();
    assert_recent(&fixture);
}

#[test]
fn owner_record_get_advances_activity_only_when_the_utc_day_changes() {
    let mut fixture = Fixture::new(2);
    publish(
        &fixture,
        &publication(&fixture, RecordKind::RECOVERY, 1, 1, None, &[vec![1; 49]]),
    );
    dormant(&mut fixture);
    let request = RecordGet {
        kind: RecordKind::RECOVERY,
        record_id: None,
        page_index: 0,
        read_proof: None,
        ext: Default::default(),
    };
    for (request_id, elapsed) in [(73, 0), (74, DAY_MS)] {
        fixture.clock.wall_ms += elapsed;
        fixture.clock.monotonic_ms += elapsed;
        let reply = fixture
            .store
            .record_get(
                fixture.clock,
                Some(&fixture.actors[0]),
                &fixture.context(0, request_id),
                &request,
            )
            .unwrap();
        assert_eq!(reply.page.as_slice(), &[1; 49]);
        assert_eq!(row(&fixture).state, SlotState::ACTIVE);
        assert!(row(&fixture).backfill.is_none());
        assert_eq!(
            u64::from(row(&fixture).last_seen_day),
            fixture.clock.wall_ms / DAY_MS
        );
    }
    let fixture = fixture.reopen();
    assert_eq!(row(&fixture).state, SlotState::ACTIVE);
    assert_eq!(
        u64::from(row(&fixture).last_seen_day),
        fixture.clock.wall_ms / DAY_MS
    );
}

/// A public authority-read capability is byte-bounded per grant and endpoint;
/// repeating the same snapshot pages cannot force unbounded egress.
#[test]
fn public_authority_reads_are_bounded_per_grant_and_endpoint() {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::{CanonicalBytes, encode_canonical_body},
        mailbox::{
            grants::{AuthorityReadGrant, GrantKind, GrantState, GrantUpdate},
            provisioning::Plan,
            requests::{GrantBatch, RecordReadProof},
        },
        wire::Ed25519Signature,
    };
    let mut plan = Plan::DEFAULT_CERTIFICATE;
    plan.authority_budget_bytes = 8192;
    let fixture = Fixture::with_plan(2, plan);
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            1,
            1,
            None,
            &[vec![1; 512]],
        ),
    );
    let id =
        hub_crypto::mailbox::authority_read_id(fixture.allocation, fixture.writer.public_key())
            .unwrap();
    let grant = AuthorityReadGrant {
        id,
        read_key: fixture.writer.public_key().into_bytes(),
        revision: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    fixture
        .store
        .grant_batch(
            &fixture.actors[1],
            &fixture.context(1, 75),
            &GrantBatch {
                grants: BoundedVec::new(vec![
                    CanonicalBytes::from_value(&GrantUpdate {
                        kind: GrantKind::AUTHORITY_READ,
                        id,
                        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                        ext:
                            hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(
                                fixture.writer.public_key().into_bytes(),
                            ),
                    })
                    .unwrap(),
                ])
                .unwrap(),
                ext: Default::default(),
            },
            fixture.clock,
        )
        .unwrap()
        .into_outcome();
    let context = fixture.context(1, 76);
    let request = fixture
        .writer
        .sign_record_get(
            id,
            RecordGet {
                kind: RecordKind::ACCOUNT_AUTHORITY,
                record_id: None,
                page_index: 0,
                read_proof: Some(
                    CanonicalBytes::from_value(&RecordReadProof {
                        grant_id: id,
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
    for _ in 0..32 {
        let reply = fixture
            .store
            .record_get(fixture.clock, None, &context, &request)
            .unwrap();
        assert_eq!(reply.page.as_slice(), &[1; 512]);
    }
    assert!(matches!(
        fixture
            .store
            .record_get(fixture.clock, None, &context, &request),
        Err(crate::StoreError::RetryLater)
    ));
}

#[test]
fn authority_read_grant_does_not_touch_an_unrelated_supplied_actor() {
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        codec::{CanonicalBytes, encode_canonical_body},
        mailbox::{
            grants::{AuthorityReadGrant, GrantKind, GrantState, GrantUpdate},
            requests::{GrantBatch, RecordReadProof},
        },
        wire::Ed25519Signature,
    };
    let mut fixture = Fixture::new(2);
    publish(
        &fixture,
        &publication(
            &fixture,
            RecordKind::ACCOUNT_AUTHORITY,
            1,
            1,
            None,
            &[vec![1; 40]],
        ),
    );
    let id =
        hub_crypto::mailbox::authority_read_id(fixture.allocation, fixture.writer.public_key())
            .unwrap();
    let grant = AuthorityReadGrant {
        id,
        read_key: fixture.writer.public_key().into_bytes(),
        revision: 1,
        state: GrantState::ACTIVE,
        ext: Default::default(),
    };
    fixture
        .store
        .grant_batch(
            &fixture.actors[1],
            &fixture.context(1, 75),
            &GrantBatch {
                grants: BoundedVec::new(vec![
                    CanonicalBytes::from_value(&GrantUpdate {
                        kind: GrantKind::AUTHORITY_READ,
                        id,
                        payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
                        ext:
                            hub_core::mailbox::allocation_binding::AllocationBindingExtensions::new(
                                fixture.writer.public_key().into_bytes(),
                            ),
                    })
                    .unwrap(),
                ])
                .unwrap(),
                ext: Default::default(),
            },
            fixture.clock,
        )
        .unwrap()
        .into_outcome();
    dormant(&mut fixture);
    let previous = row(&fixture);
    let context = fixture.context(1, 76);
    let request = fixture
        .writer
        .sign_record_get(
            id,
            RecordGet {
                kind: RecordKind::ACCOUNT_AUTHORITY,
                record_id: None,
                page_index: 0,
                read_proof: Some(
                    CanonicalBytes::from_value(&RecordReadProof {
                        grant_id: id,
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
    let writes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = std::sync::Arc::clone(&writes);
    fixture
        .store
        .message_disk
        .set_fault_hook(Some(std::sync::Arc::new(move |event| {
            if matches!(
                event,
                crate::capacity::BackendEvent::BeforeWrite
                    | crate::capacity::BackendEvent::AfterSync
            ) {
                observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            Ok(())
        })))
        .unwrap();
    for actor in [None, Some(&fixture.actors[0])] {
        let reply = fixture
            .store
            .record_get(fixture.clock, actor, &context, &request)
            .unwrap();
        assert_eq!(reply.page.as_slice(), &[1; 40]);
    }
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
    let after = row(&fixture);
    assert_eq!(after.state, SlotState::DORMANT);
    assert_eq!(after.last_seen_day, previous.last_seen_day);
}
