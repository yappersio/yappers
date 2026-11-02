//! An uncertain old ID settles before a new outer variant can transmit.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{
    bounded::BoundedVec, codec::CanonicalBytes,
    mailbox::storage_types::client_send::ClientSendVariant,
};
use hub_store::mailbox::send_intent::{VariantEvidence, reduce_variant_evidence};

#[test]
fn old_status_wins_before_new_put_and_cancellation_preserves_old_uncertainty() {
    let mut row = tests::row(false);
    let mut destinations = row.destinations.as_slice().to_vec();
    let mut destination = destinations[0].decode().unwrap();
    let original = destination.header.clone().unwrap();
    destination.prior = BoundedVec::new(vec![
        CanonicalBytes::from_value(&ClientSendVariant {
            ticket: destination.ticket.clone(),
            header: original.clone(),
            committed: false,
            ever_committed: false,
            uncertain: true,
            retry_at_ms: 1000,
            last_status_at_ms: 0,
            ext: Default::default(),
        })
        .unwrap(),
    ])
    .unwrap();
    let mut ticket = destination.ticket.decode().unwrap();
    ticket.epoch = 2;
    ticket.grant_revision = 2;
    destination.ticket = CanonicalBytes::from_value(&ticket).unwrap();
    let mut header = original.decode().unwrap();
    header.epoch = 2;
    header.copy_id = CopyId::from_bytes([99; 32]);
    destination.header = Some(CanonicalBytes::from_value(&header).unwrap());
    destinations[0] = CanonicalBytes::from_value(&destination).unwrap();
    row.destinations = BoundedVec::new(destinations).unwrap();
    let opportunity = SendOpportunity {
        now_ms: 1000,
        live_link: false,
        live_started_at_ms: Some(0),
        authority_ready: 3,
    };
    let old_id = original.decode().unwrap().copy_id;
    let status = SendWork::StatusVariant {
        store: StoreId::from_bytes([1; 16]),
        copy_id: old_id,
    };
    let work = next_work(&row, opportunity).unwrap();
    assert!(work.contains(&status));
    assert!(!work.contains(&SendWork::Put(StoreId::from_bytes([1; 16]))));
    let canceled = cancel(&row).unwrap();
    assert_eq!(canceled.phase, SendPhase::CANCEL_PENDING);
    assert_eq!(next_work(&canceled, opportunity).unwrap(), [status]);
    let refusal = refuse_copy(
        &row,
        StoreId::from_bytes([1; 16]),
        old_id,
        &hub_core::mailbox::error::ErrorReply {
            code: hub_core::mailbox::error::ErrorCode::RETRY_LATER,
            retry_after_ms: 10000,
            current_revision: 0,
            unsupported_kind: hub_core::mailbox::ops::FrameKind::STATUS,
            ext: Default::default(),
        },
        1000,
        1000,
    )
    .unwrap();
    assert!(
        !next_work(&refusal.row, opportunity)
            .unwrap()
            .contains(&status)
    );
    let prior = refusal.row.destinations.as_slice()[0]
        .decode()
        .unwrap()
        .prior
        .as_slice()[0]
        .decode()
        .unwrap();
    assert!(prior.uncertain);
    assert_eq!(prior.retry_at_ms, 11000);
    let committed = reduce_variant_evidence(
        &row,
        StoreId::from_bytes([1; 16]),
        old_id,
        VariantEvidence::Committed {
            observed_at_ms: 1000,
        },
    )
    .unwrap();
    assert_eq!(committed.progress, DeliveryProgress::SENT);
    assert!(
        !next_work(&committed, opportunity)
            .unwrap()
            .contains(&SendWork::Put(StoreId::from_bytes([1; 16])))
    );
    let in_flight = hub_store::mailbox::send_intent::reduce_evidence(
        &committed,
        hub_store::mailbox::send_intent::SendEvidence::Uncertain {
            store: StoreId::from_bytes([1; 16]),
            retry_at_ms: 1000,
        },
    )
    .unwrap();
    assert!(
        next_work(&in_flight, opportunity)
            .unwrap()
            .contains(&SendWork::Status(StoreId::from_bytes([1; 16])))
    );
    let gone = reduce_variant_evidence(
        &row,
        StoreId::from_bytes([1; 16]),
        old_id,
        VariantEvidence::Gone {
            observed_at_ms: 1000,
        },
    )
    .unwrap();
    assert!(
        next_work(&gone, opportunity)
            .unwrap()
            .contains(&SendWork::Put(StoreId::from_bytes([1; 16])))
    );
}
