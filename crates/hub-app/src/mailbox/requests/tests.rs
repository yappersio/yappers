//! Current first-contact control leads to a visible encrypted offline reply with no live peer socket.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::{
    acquisition::{AcquisitionCoordinator, tests::fixture::publication},
    codes::own_discovery,
    fetch::{FetchCoordinator, FetchReceiver},
    receive::RepositoryFetchReceiver,
    tickets::{RequestDraft, compose_request},
};
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_service};
use std::sync::Arc;
mod reply;

#[tokio::test]
async fn first_contact_installs_a_root_free_ticket_then_an_offline_reply_reaches_visible_history() {
    let sender = Fixture::with_accounts(11, 22, false);
    let recipient = Fixture::with_accounts(22, 11, false);
    assert_eq!(sender.local.account(), recipient.peer.account());
    assert_eq!(recipient.local.account(), sender.peer.account());
    for fixture in [&sender, &recipient] {
        assert_eq!(
            fixture
                .store
                .local_identity()
                .unwrap()
                .unwrap()
                .account_id(),
            fixture.local.account()
        );
        assert!(
            !fixture
                .store
                .account_views()
                .accepted_contact_since_published(fixture.local.account(), fixture.peer.account())
                .unwrap()
        );
        crate::mailbox::fetch::tests::production::install(fixture);
    }
    let (sender_publication, _) = publication(&sender);
    let (recipient_publication, recipient_locator) = publication(&recipient);
    let request = compose_request(
        &sender.store,
        sender.local.account(),
        &sender.local.device,
        &sender.local.certificate,
        RequestDraft {
            request_id: [120; 16],
            recipient: recipient.local.account(),
            name: "Sender",
            greeting: "Can we talk asynchronously?",
            created_at: 1000,
        },
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    // compose_request has only the active device, cached root certificate and
    // synchronized grant/MRS state: no root signer is used by this operation.
    let discovery = own_discovery(
        &recipient.store,
        recipient.local.account(),
        "Recipient",
        |_| Some(owner_service().public_key()),
    )
    .unwrap();
    let prepared = sender
        .store
        .mailbox()
        .prepare_request_intent(
            request.clone(),
            &discovery,
            1000,
            |_| Some(owner_service().public_key()),
            &mut Entropy(120),
        )
        .unwrap();
    let outgoing = sender
        .store
        .mailbox()
        .persist_request_intent(prepared)
        .unwrap();
    let destination = outgoing.destinations.as_slice()[0].decode().unwrap();
    let source = destination.store;
    let copy =
        hub_core::codec::CanonicalBytes::<hub_core::mailbox::copy::Copy, 278762>::from_bytes(
            destination.copy.as_bytes().to_vec(),
        )
        .unwrap();
    assert!(
        recipient
            .store
            .mailbox()
            .try_stage_control(recipient.local.account(), source, &copy, 1100)
            .unwrap()
    );
    assert!(
        recipient
            .store
            .mailbox()
            .load_ticket(recipient.local.account(), sender.local.account())
            .unwrap()
            .is_none()
    );
    assert!(
        recipient
            .store
            .mailbox()
            .pending_acks(recipient.local.account(), source, 64)
            .unwrap()
            .is_empty()
    );
    let accept_sender = sender.peer_acceptance();
    let accept_recipient = recipient.peer_acceptance();
    let sender_account = sender.local.account();
    let recipient_account = recipient.local.account();
    let recipient_manifest = recipient.local.manifest().clone();
    let recipient_store = Arc::new(recipient.store);
    let job = recipient_store
        .mailbox()
        .claim_control_due(recipient_account, 1200, 64)
        .unwrap()
        .jobs
        .remove(0);
    let coordinator = ControlCoordinator::new(AcquisitionCoordinator::new());
    // Only P is connected. S remains trusted in the local registry but is
    // unavailable; verifying its carried signature does not require a session.
    let sources = [sender_publication];
    for conflicting in [false, true] {
        let result = coordinator
            .opportunity(
                Arc::clone(&recipient_store),
                MailboxControlRequest {
                    job: job.clone(),
                    now_ms: 1200,
                    admission: coordinator
                        .acquisition
                        .enter(recipient_account, sender_account)
                        .unwrap(),
                },
                &sources,
                |id| {
                    if id == Fixture::stores()[0] {
                        Some(owner_service().public_key())
                    } else if id == Fixture::stores()[1] && conflicting {
                        Some(
                            hub_crypto::mailbox::MailboxSigningKey::from_seed([212; 32].into())
                                .public_key(),
                        )
                    } else {
                        None
                    }
                },
                &mut Entropy(123),
            )
            .await;
        assert!(matches!(result, Err(ControlError::TrustBinding)));
        assert!(sources[0].calls.lock().unwrap().is_empty());
        assert!(
            recipient_store
                .mailbox()
                .load_ticket(recipient_account, sender_account)
                .unwrap()
                .is_none()
        );
        assert!(
            recipient_store
                .mailbox()
                .control_events(recipient_account, None, 64)
                .unwrap()
                .events
                .is_empty()
        );
        assert!(
            recipient_store
                .mailbox()
                .pending_acks(recipient_account, source, 64)
                .unwrap()
                .is_empty()
        );
    }
    assert!(matches!(
        coordinator
            .opportunity(
                Arc::clone(&recipient_store),
                MailboxControlRequest {
                    job,
                    now_ms: 1200,
                    admission: coordinator
                        .acquisition
                        .enter(recipient_account, sender_account)
                        .unwrap()
                },
                &sources,
                |id| Fixture::stores()
                    .contains(&id)
                    .then_some(owner_service().public_key()),
                &mut Entropy(123)
            )
            .await
            .unwrap(),
        ControlTurn::Installed
    ));
    assert!(
        !recipient_store
            .account_views()
            .accepted_contact_since_published(recipient_account, sender_account)
            .unwrap()
    );
    assert!(
        recipient_store
            .mailbox()
            .load_ticket(recipient_account, sender_account)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        recipient_store
            .mailbox()
            .control_events(recipient_account, None, 64)
            .unwrap()
            .events
            .len(),
        1
    );
    assert_eq!(
        recipient_store
            .mailbox()
            .pending_acks(recipient_account, source, 64)
            .unwrap()
            .len(),
        1
    );
    let authority_calls = {
        let requests = sources[0].calls.lock().unwrap();
        assert_eq!(requests.first().unwrap(), &(None, 0));
        assert_eq!(requests.last().unwrap(), &(None, 0));
        requests.len()
    };
    // These are explicit fixture user/relationship actions after verified
    // control. Merely receiving the request above did not accept either peer.
    accept_recipient.accept_peer(&recipient_store);
    accept_sender.accept_peer(&sender.store);
    let latest = recipient_store
        .mailbox()
        .load_control_authority(recipient_account, sender_account)
        .unwrap()
        .unwrap();
    let prepared = recipient_store
        .mailbox()
        .prepare_request_ticket(recipient_account, &request, &latest, 1300, |_| {
            Some(owner_service().public_key())
        })
        .unwrap();
    recipient_store.mailbox().install_ticket(prepared).unwrap();
    assert_eq!(
        recipient_store
            .mailbox()
            .load_ticket(recipient_account, sender_account)
            .unwrap()
            .unwrap()
            .ticket()
            .as_bytes(),
        request.mailbox().unwrap().reply_ticket.as_bytes()
    );
    let (delivery, copy) = reply::compose(
        &recipient_store,
        sender_account,
        &recipient.local.device,
        &recipient.local.certificate,
        &recipient_manifest,
        recipient_locator,
        &recipient_publication,
    );
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(sender.store)));
    let device = Arc::new(sender.local.device);
    let mut receiver = RepositoryFetchReceiver::new(
        Arc::clone(&app),
        sender_account,
        Arc::clone(&device),
        Vec::new(),
        Arc::new(|| Some(4000)),
    )
    .unwrap();
    let fetch = FetchCoordinator::new(sender_account);
    let opportunity = fetch.begin().unwrap();
    receiver
        .receive(Fixture::stores()[0], copy, opportunity.lease())
        .await
        .unwrap();
    let history = app
        .store()
        .message_archive()
        .page_at(sender_account, recipient_account, None, 64, 4000)
        .unwrap();
    assert_eq!(history.messages.len(), 1);
    assert_eq!(history.messages[0].delivery_id(), delivery);
    assert_eq!(
        hub_crypto::open_local_message(
            &device,
            &history.messages[0].binding(&device).unwrap(),
            history.messages[0].sealed()
        )
        .unwrap(),
        reply::MESSAGE
    );
    assert_eq!(
        app.store()
            .mailbox()
            .pending_acks(sender_account, Fixture::stores()[0], 64)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(sources[0].calls.lock().unwrap().len(), authority_calls);
}
