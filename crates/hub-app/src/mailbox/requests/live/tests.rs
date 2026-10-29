//! Socket-free actual controller tests distinguish raw, verified and accepted evidence.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::{
    acquisition::tests::fixture::{Source, publication},
    tickets::{RequestDraft, compose_request},
};
use hub_store::mailbox::test_support::{Entropy, Fixture, install_receive_grants, owner_service};

fn fixture() -> (Fixture, Fixture, ClientControlSemanticRow) {
    let sender = Fixture::with_accounts(22, 11, false);
    let recipient = Fixture::with_accounts(11, 22, false);
    install_receive_grants(&sender);
    let request = compose_request(
        &sender.store,
        sender.local.account(),
        &sender.local.device,
        &sender.local.certificate,
        RequestDraft {
            request_id: [181; 16],
            recipient: recipient.local.account(),
            name: "Sender",
            greeting: "live then current",
            created_at: 1000,
        },
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let prepared = recipient
        .store
        .mailbox()
        .prepare_live_request(
            recipient.local.account(),
            &recipient.local.device,
            &request,
            1100,
        )
        .unwrap();
    recipient
        .store
        .mailbox()
        .stage_live_request(prepared, true)
        .unwrap();
    let event = recipient
        .store
        .mailbox()
        .live_request_events(recipient.local.account(), None, 64)
        .unwrap()
        .events
        .remove(0);
    (sender, recipient, event)
}

#[tokio::test]
async fn live_foreground_verification_installs_no_ticket_or_document_consent() {
    let (sender, recipient, event) = fixture();
    let (source, _) = publication(&sender);
    let account = recipient.local.account();
    let peer = sender.local.account();
    let store = Arc::new(recipient.store);
    let before = store.relationships().usage(account).unwrap();
    let (coordinator, admission) = admitted(&event);
    let turn = coordinator
        .opportunity_live(
            Arc::clone(&store),
            LiveControlRequest {
                admission,
                event,
                now_ms: 1200,
            },
            std::slice::from_ref(&source),
            |_| Some(owner_service().public_key()),
            &mut Entropy(182),
        )
        .await
        .unwrap();
    assert!(matches!(turn, ControlTurn::Installed));
    assert!(
        store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
    let events = store
        .mailbox()
        .control_events(account, None, 64)
        .unwrap()
        .events;
    assert_eq!(events.len(), 1);
    assert!(!events[0].handled);
    assert!(
        store
            .mailbox()
            .load_ticket(account, peer)
            .unwrap()
            .is_none()
    );
    assert_eq!(store.relationships().usage(account).unwrap(), before);
    assert!(
        !store
            .account_views()
            .accepted_contact_since_published(account, peer)
            .unwrap()
    );
}

#[tokio::test]
async fn live_authority_continuation_survives_a_new_controller_without_refetching_page_zero() {
    let (_, recipient, event) = fixture();
    let account = recipient.local.account();
    let mut source = Source::plain(
        1,
        hub_core::mailbox::records::RecordKind::ACCOUNT_AUTHORITY,
        6,
    );
    let store = Arc::new(recipient.store);
    let (coordinator, admission) = admitted(&event);
    let first = coordinator
        .opportunity_live(
            Arc::clone(&store),
            LiveControlRequest {
                admission,
                event: event.clone(),
                now_ms: 1200,
            },
            std::slice::from_ref(&source),
            |_| Some(owner_service().public_key()),
            &mut Entropy(183),
        )
        .await
        .unwrap();
    assert!(matches!(first, ControlTurn::Pending));
    let job = store
        .mailbox()
        .live_request_authority_job(&event)
        .unwrap()
        .unwrap();
    let before = store.persisted_rows_fingerprint().unwrap();
    let mut foreign = event.clone();
    foreign.peer = recipient.local.account();
    assert!(
        store
            .mailbox()
            .set_live_request_authority_job(&foreign, job)
            .is_err()
    );
    assert!(
        store
            .mailbox()
            .set_live_request_authority_job(&event, [185; 16])
            .is_err()
    );
    assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
    assert_eq!(
        store
            .mailbox()
            .record_progress(account, job)
            .unwrap()
            .unwrap()
            .row()
            .next_page,
        4
    );
    source.fail = true;
    let (coordinator, admission) = admitted(&event);
    assert!(
        coordinator
            .opportunity_live(
                Arc::clone(&store),
                LiveControlRequest {
                    admission,
                    event: event.clone(),
                    now_ms: 1300
                },
                std::slice::from_ref(&source),
                |_| Some(owner_service().public_key()),
                &mut Entropy(184)
            )
            .await
            .is_err()
    );
    assert_eq!(
        source.calls.lock().unwrap().last(),
        Some(&(Some([7; 32]), 4))
    );
    assert_eq!(
        store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .len(),
        1
    );
    assert!(
        store
            .mailbox()
            .control_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
    let (coordinator, admission) = admitted(&event);
    let expired = coordinator
        .opportunity_live(
            Arc::clone(&store),
            LiveControlRequest {
                admission,
                now_ms: event.not_after,
                event: event.clone(),
            },
            std::slice::from_ref(&source),
            |_| Some(owner_service().public_key()),
            &mut Entropy(186),
        )
        .await
        .unwrap();
    assert!(matches!(expired, ControlTurn::Expired));
    assert!(
        store
            .mailbox()
            .live_request_authority_job(&event)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .is_empty()
    );
}

fn admitted(
    event: &hub_core::mailbox::storage_types::client_ticket::ClientControlSemanticRow,
) -> (ControlCoordinator, crate::mailbox::acquisition::Lease) {
    let acquisition = AcquisitionCoordinator::new();
    let admission = acquisition.enter(event.account, event.peer).unwrap();
    (ControlCoordinator::new(acquisition), admission)
}
