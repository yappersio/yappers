//! Every registered store refusal has an explicit, scoped and non-positive state exit.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use hub_core::{
    codec::encode_canonical_body,
    mailbox::{
        error::{ErrorCode, ErrorReply},
        ops::FrameKind,
    },
};
use hub_store::mailbox::send_intent::{SendEvidence, reduce_evidence};

fn error(code: ErrorCode) -> ErrorReply {
    let reply = ErrorReply {
        code,
        retry_after_ms: 1000,
        current_revision: 0,
        unsupported_kind: if code == ErrorCode::UNSUPPORTED {
            FrameKind::PUT
        } else {
            FrameKind::NONE
        },
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&reply).is_ok());
    reply
}
fn opportunity(now_ms: u64) -> SendOpportunity {
    SendOpportunity {
        now_ms,
        live_link: false,
        live_started_at_ms: Some(0),
        authority_ready: 3,
    }
}
fn assert_frozen(before: &ClientSendRow, after: &ClientSendRow) {
    assert_eq!(before.intent_seed, after.intent_seed);
    assert_eq!(before.inner_hash, after.inner_hash);
    assert_eq!(before.artifact_hash, after.artifact_hash);
    assert_eq!(before.not_after, after.not_after);
    assert_eq!(before.target_manifest, after.target_manifest);
    assert!(before.targets == after.targets);
    for (before, after) in before
        .destinations
        .as_slice()
        .iter()
        .zip(after.destinations.as_slice())
    {
        assert!(before.decode().unwrap().ticket == after.decode().unwrap().ticket);
        assert!(before.decode().unwrap().header == after.decode().unwrap().header);
    }
}

#[test]
fn all_fifteen_error_codes_cover_owner_contact_and_exact_copy_routing() {
    let cases = [
        (
            ErrorCode::UPDATE_REQUIRED,
            Some(Reconcile::Feature),
            Some(Reconcile::Feature),
        ),
        (
            ErrorCode::MALFORMED,
            Some(Reconcile::StoreIntegrity),
            Some(Reconcile::StoreIntegrity),
        ),
        (
            ErrorCode::AUTH_FAILED,
            Some(Reconcile::Credential),
            Some(Reconcile::Credential),
        ),
        (
            ErrorCode::ADMISSION_DENIED,
            Some(Reconcile::Ticket),
            Some(Reconcile::OwnerControl),
        ),
        (
            ErrorCode::CONFLICT,
            Some(Reconcile::Ticket),
            Some(Reconcile::OwnerControl),
        ),
        (
            ErrorCode::STALE_CONTROL,
            Some(Reconcile::Ticket),
            Some(Reconcile::OwnerControl),
        ),
        (
            ErrorCode::EXPIRED,
            Some(Reconcile::Clock),
            Some(Reconcile::Clock),
        ),
        (ErrorCode::QUOTA, None, None),
        (ErrorCode::STORE_FULL, None, None),
        (ErrorCode::RETRY_LATER, None, None),
        (
            ErrorCode::NOT_FOUND,
            Some(Reconcile::Ticket),
            Some(Reconcile::OwnerControl),
        ),
        (
            ErrorCode::CONTROL_REBUILD_REQUIRED,
            Some(Reconcile::ContactControl),
            Some(Reconcile::OwnerControl),
        ),
        (
            ErrorCode::INTEGRITY_FAILURE,
            Some(Reconcile::StoreIntegrity),
            Some(Reconcile::StoreIntegrity),
        ),
        (
            ErrorCode::UNSUPPORTED,
            Some(Reconcile::Feature),
            Some(Reconcile::Feature),
        ),
        (
            ErrorCode::WORK_REQUIRED,
            Some(Reconcile::UnexpectedWork),
            Some(Reconcile::UnexpectedWork),
        ),
    ];
    for own in [false, true] {
        for (code, contact, owner) in cases {
            let row = tests::row(own);
            let store = StoreId::from_bytes([1; 16]);
            let copy = row.destinations.as_slice()[0]
                .decode()
                .unwrap()
                .header
                .unwrap()
                .decode()
                .unwrap()
                .copy_id;
            let direct = refuse(&row, store, &error(code), 6000, 1000).unwrap();
            let exact = refuse_copy(&row, store, copy, &error(code), 6000, 1000).unwrap();
            assert!(direct.row == exact.row);
            assert_eq!(direct.reconcile, if own { owner } else { contact });
            assert_eq!(direct.row.progress, DeliveryProgress::SENDING);
            assert_frozen(&row, &direct.row);
        }
    }
}

#[test]
fn expired_before_deadline_samples_clock_and_after_deadline_preserves_positive_evidence() {
    let row = tests::row(false);
    let server = StoreId::from_bytes([1; 16]);
    let deadline = row.not_after.unwrap();
    let early = refuse(&row, server, &error(ErrorCode::EXPIRED), deadline - 1, 1000).unwrap();
    assert_eq!(early.reconcile, Some(Reconcile::Clock));
    assert_eq!(early.row.phase, row.phase);
    let expired = refuse(&row, server, &error(ErrorCode::EXPIRED), deadline, 1000).unwrap();
    assert_eq!(expired.row.phase, SendPhase::EXPIRED);
    assert_eq!(expired.reconcile, None);
    let sent = reduce_evidence(
        &row,
        SendEvidence::StoreCommitted {
            store: StoreId::from_bytes([2; 16]),
            observed_at_ms: 6000,
        },
    )
    .unwrap();
    let incomplete = refuse(&sent, server, &error(ErrorCode::EXPIRED), deadline, 1000).unwrap();
    assert_eq!(incomplete.row.phase, SendPhase::PROTECTION_INCOMPLETE);
    assert_eq!(incomplete.row.progress, DeliveryProgress::SENT);
    assert_frozen(&row, &incomplete.row);
}

#[test]
fn malformed_stops_the_uncommitted_intent_and_work_required_never_solves_a_contact_put() {
    let row = tests::row(false);
    let server = StoreId::from_bytes([1; 16]);
    let malformed = refuse(&row, server, &error(ErrorCode::MALFORMED), 6000, 1000).unwrap();
    assert_eq!(malformed.row.phase, SendPhase::INTEGRITY_BLOCKED);
    assert!(
        next_work(&malformed.row, opportunity(7000))
            .unwrap()
            .is_empty()
    );
    let work = refuse(&row, server, &error(ErrorCode::WORK_REQUIRED), 6000, 1000).unwrap();
    assert_eq!(work.reconcile, Some(Reconcile::UnexpectedWork));
    let actions = next_work(&work.row, opportunity(7000)).unwrap();
    assert!(!actions.contains(&SendWork::Put(server)));
    assert!(actions.contains(&SendWork::Put(StoreId::from_bytes([2; 16]))));
}

#[test]
fn update_required_is_scoped_while_the_other_store_completes() {
    let row = tests::row(false);
    let primary = StoreId::from_bytes([1; 16]);
    let secondary = StoreId::from_bytes([2; 16]);
    let refusal = refuse(
        &row,
        primary,
        &error(ErrorCode::UPDATE_REQUIRED),
        6000,
        1000,
    )
    .unwrap();
    assert!(
        refusal.row.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .unavailable
    );
    assert!(
        !refusal.row.destinations.as_slice()[1]
            .decode()
            .unwrap()
            .unavailable
    );
    assert!(
        next_work(&refusal.row, opportunity(7000))
            .unwrap()
            .contains(&SendWork::Put(secondary))
    );
    let committed = reduce_evidence(
        &refusal.row,
        SendEvidence::StoreCommitted {
            store: secondary,
            observed_at_ms: 7000,
        },
    )
    .unwrap();
    assert_eq!(committed.progress, DeliveryProgress::SENT);
    assert!(!committed.hard_complete);
    assert_frozen(&row, &committed);
}

#[test]
fn all_unavailable_destinations_end_in_feature_unavailable_without_false_success() {
    let row = tests::row(false);
    let first = refuse(
        &row,
        StoreId::from_bytes([1; 16]),
        &error(ErrorCode::UNSUPPORTED),
        6000,
        1000,
    )
    .unwrap();
    let both = refuse(
        &first.row,
        StoreId::from_bytes([2; 16]),
        &error(ErrorCode::UPDATE_REQUIRED),
        6000,
        1000,
    )
    .unwrap();
    assert_eq!(both.row.phase, SendPhase::FEATURE_UNAVAILABLE);
    assert_eq!(both.row.progress, DeliveryProgress::SENDING);
    assert!(!both.row.hard_complete);
    assert!(next_work(&both.row, opportunity(7000)).unwrap().is_empty());
}

#[test]
fn refusals_never_resolve_an_earlier_lost_current_copy_result() {
    let primary = StoreId::from_bytes([1; 16]);
    let row = reduce_evidence(
        &tests::row(false),
        SendEvidence::Uncertain {
            store: primary,
            retry_at_ms: 6000,
        },
    )
    .unwrap();
    for code in [
        ErrorCode::AUTH_FAILED,
        ErrorCode::RETRY_LATER,
        ErrorCode::STALE_CONTROL,
        ErrorCode::QUOTA,
    ] {
        let refused = refuse(&row, primary, &error(code), 6000, 1000).unwrap();
        assert!(
            refused.row.destinations.as_slice()[0]
                .decode()
                .unwrap()
                .uncertain
        );
        let actions = next_work(&refused.row, opportunity(7000)).unwrap();
        assert!(actions.contains(&SendWork::Status(primary)));
        assert!(!actions.contains(&SendWork::Put(primary)));
    }
}

#[test]
fn malformed_is_scoped_to_its_destination_when_the_other_store_has_the_same_frozen_bytes() {
    let primary = StoreId::from_bytes([1; 16]);
    let secondary = StoreId::from_bytes([2; 16]);
    let row = reduce_evidence(
        &tests::row(false),
        SendEvidence::StoreCommitted {
            store: secondary,
            observed_at_ms: 6000,
        },
    )
    .unwrap();
    let copy = row.destinations.as_slice()[0]
        .decode()
        .unwrap()
        .header
        .unwrap()
        .decode()
        .unwrap()
        .copy_id;
    let refusal = refuse_copy(
        &row,
        primary,
        copy,
        &error(ErrorCode::MALFORMED),
        6000,
        1000,
    )
    .unwrap();
    assert_eq!(refusal.reconcile, Some(Reconcile::StoreIntegrity));
    assert_ne!(refusal.row.phase, SendPhase::INTEGRITY_BLOCKED);
    assert_eq!(refusal.row.progress, DeliveryProgress::SENT);
    assert!(
        refusal.row.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .unavailable
    );
    assert!(
        refusal.row.destinations.as_slice()[1]
            .decode()
            .unwrap()
            .has_custody()
            .unwrap()
    );
    assert!(
        !next_work(&refusal.row, opportunity(7000))
            .unwrap()
            .contains(&SendWork::Put(primary))
    );
    assert_frozen(&row, &refusal.row);
}

/// A store that failed one disk write is asked again after the backoff, not left out for good.
#[test]
fn a_store_that_failed_once_is_tried_again() {
    let row = tests::row(false);
    let primary = StoreId::from_bytes([1; 16]);
    let refusal = refuse(
        &row,
        primary,
        &error(ErrorCode::INTEGRITY_FAILURE),
        6000,
        5000,
    )
    .unwrap();
    let destination = refusal.row.destinations.as_slice()[0].decode().unwrap();
    assert!(!destination.unavailable);
    let put = SendWork::Put(primary);
    assert!(
        !next_work(&refusal.row, opportunity(7000))
            .unwrap()
            .contains(&put)
    );
    assert!(
        next_work(&refusal.row, opportunity(destination.retry_at_ms))
            .unwrap()
            .contains(&put)
    );
}
