//! Option B policy tests use durable-shaped rows and no network timers or endpoints.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::CanonicalBytes,
    ids::{AccountId, DeliveryId, DeviceId},
    mailbox::{
        copy::{CopyHeader, SizeClass, Wake},
        ids::{CopyId, GrantId},
        storage_types::client_send::{ClientSendDestination, ClientSendTarget},
        ticket::StoreTicket,
    },
};
use hub_store::mailbox::send_intent::{CompactSend, SendEvidence, SendKey, reduce_evidence};

pub(in crate::mailbox) fn row(own: bool) -> ClientSendRow {
    let account = AccountId::from_bytes([1; 32]);
    let mut row = CompactSend::new(
        SendKey {
            account,
            logical_id: DeliveryId::from_bytes([2; 16]),
            revision: 0,
            kind: if own {
                InnerKind::OWN_HISTORY
            } else {
                InnerKind::PACKET
            },
        },
        if own {
            account
        } else {
            AccountId::from_bytes([3; 32])
        },
        DeliveryId::from_bytes([4; 16]),
        1000,
        [5; 32],
    )
    .unwrap()
    .row()
    .clone();
    row.target_manifest = [7; 32];
    row.source_revision = 1;
    row.artifact_hash = [6; 32];
    row.phase = if own {
        SendPhase::HARD_COMPLETE
    } else {
        SendPhase::HARD_PENDING
    };
    row.not_after = Some(10_000_000);
    row.inner_hash = Some([8; 32]);
    row.targets = BoundedVec::new(
        (1..=2)
            .map(|n| {
                CanonicalBytes::from_value(&ClientSendTarget {
                    device: DeviceId::from_bytes([n; 32]),
                    generation: 1,
                    ext: Default::default(),
                })
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    row.destinations = BoundedVec::new(
        (1..=2)
            .map(|n| {
                let ticket = StoreTicket {
                    store_id: StoreId::from_bytes([n; 16]),
                    grant_id: GrantId::from_bytes([if own { 0 } else { n }; 16]),
                    grant_revision: 1,
                    write_seed: [1; 32],
                    outer_key: [2; 32],
                    epoch: 1,
                    copy_key: [3; 32],
                    retention_seconds: 86_400,
                    ext: Default::default(),
                };
                let header = CopyHeader {
                    copy_id: CopyId::from_bytes([n; 32]),
                    grant_id: ticket.grant_id,
                    epoch: 1,
                    not_after: 10_000_000,
                    wake: Wake::NONE,
                    size_class: SizeClass::KIB_1,
                    ext: Default::default(),
                };
                CanonicalBytes::from_value(&ClientSendDestination {
                    ticket: CanonicalBytes::from_value(&ticket).unwrap(),
                    header: Some(CanonicalBytes::from_value(&header).unwrap()),
                    committed: false,
                    ever_committed: false,
                    uncertain: false,
                    unavailable: false,
                    retry_at_ms: 1000,
                    last_status_at_ms: 0,
                    incarnation: [0; 16],
                    prior: BoundedVec::new(Vec::new()).unwrap(),
                    ext: Default::default(),
                })
                .unwrap()
            })
            .collect(),
    )
    .unwrap();
    row
}

fn opportunity(now_ms: u64, live_link: bool, started: Option<u64>) -> SendOpportunity {
    SendOpportunity {
        now_ms,
        live_link,
        live_started_at_ms: started,
        authority_ready: 3,
    }
}
fn receipt(row: &ClientSendRow, device: u8) -> ClientSendRow {
    reduce_evidence(
        row,
        SendEvidence::Device {
            peer: row.peer,
            device: DeviceId::from_bytes([device; 32]),
            generation: 1,
            read: false,
        },
    )
    .unwrap()
}

#[test]
fn no_live_link_places_immediately_and_live_hedge_is_exactly_2500_ms() {
    let row = row(false);
    let work = next_work(&row, opportunity(1000, false, None)).unwrap();
    assert!(work.contains(&SendWork::Put(StoreId::from_bytes([1; 16]))));
    assert!(work.contains(&SendWork::Put(StoreId::from_bytes([2; 16]))));
    assert_eq!(
        next_work(&row, opportunity(3499, true, Some(1000))).unwrap(),
        [SendWork::WaitUntil(3500)]
    );
    assert_eq!(
        next_work(&row, opportunity(3500, true, Some(1000))).unwrap(),
        [
            SendWork::Put(StoreId::from_bytes([1; 16])),
            SendWork::Put(StoreId::from_bytes([2; 16]))
        ]
    );
}

#[test]
fn some_targets_confirmed_leave_only_soft_primary_and_all_confirmed_leave_no_put() {
    let some = receipt(&row(false), 1);
    assert!(some.hard_complete);
    assert_eq!(some.soft_pending, 1);
    assert_eq!(
        next_work(&some, opportunity(1000, true, Some(1000))).unwrap(),
        [SendWork::Put(StoreId::from_bytes([1; 16]))]
    );
    let all = receipt(&some, 2);
    assert_eq!(all.soft_pending, 0);
    assert!(
        next_work(&all, opportunity(1000, true, None))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn disabled_receipts_cannot_finish_hard_placement_and_uncertain_races_only_query_status() {
    let mut row = row(false);
    row.receipts_allowed = false;
    let ignored = receipt(&row, 1);
    assert!(!ignored.hard_complete);
    let row = reduce_evidence(
        &row,
        SendEvidence::Uncertain {
            store: StoreId::from_bytes([2; 16]),
            retry_at_ms: 1000,
        },
    )
    .unwrap();
    let mut enabled = row;
    enabled.receipts_allowed = true;
    let all = receipt(&receipt(&enabled, 1), 2);
    assert_eq!(
        next_work(&all, opportunity(1000, false, None)).unwrap(),
        [SendWork::Status(StoreId::from_bytes([2; 16]))]
    );
    let canceled = cancel(&all).unwrap();
    assert_eq!(
        next_work(&canceled, opportunity(1000, true, None)).unwrap(),
        [SendWork::Status(StoreId::from_bytes([2; 16]))]
    );
}

#[test]
fn own_history_waits_five_seconds_then_only_primary_and_pacing_is_thirty_per_minute() {
    let row = row(true);
    assert_eq!(
        next_work(&row, opportunity(5999, false, None)).unwrap(),
        [SendWork::WaitUntil(6000)]
    );
    assert_eq!(
        next_work(&row, opportunity(6000, false, None)).unwrap(),
        [SendWork::Put(StoreId::from_bytes([1; 16]))]
    );
    let mut pace = OwnHistoryPacer::default();
    for _ in 0..30 {
        pace.admit(1000).unwrap();
    }
    assert_eq!(pace.admit(1000), Err(61000));
    assert_eq!(pace.admit(60999), Err(61000));
    assert!(pace.admit(61000).is_ok());
}

#[test]
fn expiry_preserves_sent_and_one_scoped_failure_does_not_delay_the_other_store() {
    let row = reduce_evidence(
        &row(false),
        SendEvidence::StoreCommitted {
            store: StoreId::from_bytes([1; 16]),
            observed_at_ms: 1000,
        },
    )
    .unwrap();
    let expired = expire(&row, 10_000_000).unwrap();
    assert_eq!(expired.progress, DeliveryProgress::SENT);
    assert_eq!(expired.phase, SendPhase::PROTECTION_INCOMPLETE);
    let row = self::row(false);
    let error = hub_core::mailbox::error::ErrorReply {
        code: hub_core::mailbox::error::ErrorCode::UNSUPPORTED,
        retry_after_ms: 60000,
        current_revision: 0,
        unsupported_kind: hub_core::mailbox::ops::FrameKind::PUT,
        ext: Default::default(),
    };
    let refused = refuse(&row, StoreId::from_bytes([1; 16]), &error, 1000, 1000).unwrap();
    assert_eq!(refused.row.due_at_ms, 1000);
    assert_eq!(
        next_work(&refused.row, opportunity(1000, false, Some(1000))).unwrap(),
        [SendWork::Put(StoreId::from_bytes([2; 16]))]
    );
}

#[test]
fn cancellation_after_expiry_is_final_and_expiry_never_relabels_a_cancelled_intent() {
    let uncertain = reduce_evidence(
        &row(false),
        SendEvidence::Uncertain {
            store: StoreId::from_bytes([2; 16]),
            retry_at_ms: 1000,
        },
    )
    .unwrap();
    for phase in [
        SendPhase::EXPIRED,
        SendPhase::PROTECTION_INCOMPLETE,
        SendPhase::CANCELED,
    ] {
        let mut finished = uncertain.clone();
        finished.phase = phase;
        assert_eq!(cancel(&finished).unwrap().phase, SendPhase::CANCELED);
    }
    let mut canceled = uncertain;
    canceled.phase = SendPhase::CANCELED;
    canceled.soft_pending = 0;
    assert_eq!(
        expire(&canceled, 10_000_000).unwrap().phase,
        SendPhase::CANCELED
    );
    canceled.not_after = None;
    canceled.inner_hash = None;
    canceled.destinations = BoundedVec::new(Vec::new()).unwrap();
    assert_eq!(
        expire(&canceled, 10_000_000).unwrap().phase,
        SendPhase::CANCELED
    );
}
