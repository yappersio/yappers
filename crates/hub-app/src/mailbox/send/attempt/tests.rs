//! Cancellation and stale-source completion tests use durable production repositories.
#![allow(clippy::unwrap_used)]
use super::*;
use hub_core::mailbox::{
    error::{ErrorCode, ErrorReply},
    ops::FrameKind,
    storage_types::client_send::{DeliveryProgress, SendPhase},
};
use hub_store::mailbox::test_support::Fixture;
/// Shared current crypto/store fixtures for transport and runtime interleavings.
pub(crate) mod fixture;
pub(crate) mod own;
use fixture::*;
use std::sync::atomic::Ordering;

#[tokio::test(start_paused = true)]
async fn cancellation_of_the_network_future_keeps_a_durable_exact_status_obligation() {
    let (f, key) = frozen();
    let service = Fixture::stores().into_iter().next().unwrap();
    let attempt = PreparedContactAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Put(service),
        facts(3000),
        5000,
    )
    .unwrap();
    let mut transport = Transport::new(&attempt);
    transport.stall = true;
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(20),
            attempt.transmit(&transport, [1; 16])
        )
        .await
        .is_err()
    );
    assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    let id = attempt.copy_id();
    drop(attempt);
    let loaded = f.store.mailbox().load_send(key).unwrap().unwrap();
    let first = loaded
        .row
        .destinations
        .as_slice()
        .first()
        .unwrap()
        .decode()
        .unwrap();
    assert!(first.uncertain);
    assert_eq!(first.header.unwrap().decode().unwrap().copy_id, id);
    assert!(
        next_work(&loaded.row, facts(5000))
            .unwrap()
            .contains(&SendWork::Status(service))
    );
    let status = PreparedContactAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Status(service),
        facts(5000),
        7000,
    )
    .unwrap();
    let result = status
        .transmit(&Transport::new(&status), [2; 16])
        .await
        .unwrap();
    assert_eq!(result, ContactObservation::Gone);
    status.observe(&f.store, result, 5000).unwrap();
}

#[tokio::test]
async fn a_changed_complete_capability_is_refused_without_network_io() {
    let (f, key) = frozen();
    let service = Fixture::stores().into_iter().next().unwrap();
    let attempt = PreparedContactAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Put(service),
        facts(3000),
        5000,
    )
    .unwrap();
    let mut transport = Transport::new(&attempt);
    assert!(matches!(
        attempt.transmit(&transport, [0; 16]).await,
        Err(ClientError::RequestIdentity)
    ));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    transport.ticket.copy_key = [99; 32];
    assert!(matches!(
        attempt.transmit(&transport, [3; 16]).await,
        Err(ClientError::Authentication)
    ));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn receipt_or_cancel_before_io_fences_the_attempt_and_late_commit_stays_exact() {
    for cancel in [true, false] {
        let (f, key) = frozen();
        let service = Fixture::stores().into_iter().next().unwrap();
        let attempt = PreparedContactAttempt::prepare(
            &f.store,
            &f.local.device,
            key,
            SendWork::Put(service),
            facts(3000),
            5000,
        )
        .unwrap();
        attempt.recheck(&f.store, &f.local.device).unwrap();
        if cancel {
            let row = f.store.mailbox().load_send(key).unwrap().unwrap().row;
            f.store
                .mailbox()
                .transition_send(key, row.generation, &super::super::cancel(&row).unwrap())
                .unwrap();
        } else {
            f.store
                .mailbox()
                .apply_send_evidence(
                    key,
                    SendEvidence::Device {
                        peer: f.peer.account(),
                        device: f.peer.device.device_id(),
                        generation: f.peer.device.generation(),
                        read: false,
                    },
                )
                .unwrap();
        }
        assert!(matches!(
            attempt.recheck(&f.store, &f.local.device),
            Err(MailboxError::StateChanged)
        ));
        let result = attempt
            .observe(&f.store, ContactObservation::Committed, 3100)
            .unwrap();
        assert_eq!(
            result.progress,
            if cancel {
                DeliveryProgress::SENT
            } else {
                DeliveryProgress::DELIVERED
            }
        );
        let first = result
            .destinations
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap();
        assert!(first.committed);
        assert!(!first.uncertain);
        assert_eq!(
            first.header.unwrap().decode().unwrap().copy_id,
            attempt.copy_id()
        );
    }
}

#[test]
fn work_refusal_preserves_frozen_bytes_and_never_becomes_anonymous_work() {
    let (f, key) = frozen();
    let service = Fixture::stores().into_iter().next().unwrap();
    let before = f.store.mailbox().load_send(key).unwrap().unwrap().inner;
    let attempt = PreparedContactAttempt::prepare(
        &f.store,
        &f.local.device,
        key,
        SendWork::Put(service),
        facts(3000),
        5000,
    )
    .unwrap();
    let refused = attempt
        .refuse(
            &f.store,
            &ErrorReply {
                code: ErrorCode::WORK_REQUIRED,
                retry_after_ms: 0,
                current_revision: 0,
                unsupported_kind: FrameKind::NONE,
                ext: Default::default(),
            },
            3100,
            2000,
        )
        .unwrap();
    assert_eq!(
        refused.reconcile,
        Some(super::super::Reconcile::UnexpectedWork)
    );
    assert_ne!(refused.row.phase, SendPhase::CANCELED);
    assert_eq!(
        f.store.mailbox().load_send(key).unwrap().unwrap().inner,
        before
    );
    assert!(
        !next_work(&refused.row, facts(10_000))
            .unwrap()
            .contains(&SendWork::Put(service))
    );
}
