//! Authenticated refusals end as durable rejection or bounded integrity custody.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::*;
use crate::mailbox::fetch::{
    FetchCoordinator,
    tests::production::{install, message_copies, message_copies_at, offer_copies},
};
use hub_core::mailbox::inbox::AckDisposition;
use hub_store::mailbox::test_support::Fixture;

fn quarantined(error: MailboxError) {
    let f = Fixture::new();
    install(&f);
    let copy = message_copies(
        &f,
        1,
        101,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "terminal evidence",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    )
    .remove(0);
    let source = Fixture::stores()[0];
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    processing::quarantine(&f.store, f.local.account(), source, &copy, 2000, error).unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), source, &[id])
        .unwrap();
    assert!(plan.missing.is_empty());
    assert!(plan.acknowledgements.is_empty());
    let page = f
        .store
        .mailbox()
        .claim_quarantine_page(
            f.local.account(),
            32000,
            None,
            QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(page.scanned, 1);
    assert!(page.rows.is_empty());
    assert!(
        f.store
            .mailbox()
            .quarantine_due(f.local.account(), 32000, 64)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn archive_conflict_is_durable_integrity_custody() {
    quarantined(MailboxError::Archive(
        hub_store::MessageArchiveStoreError::DeliveryConflict,
    ));
}
#[test]
fn authority_conflict_is_durable_integrity_custody() {
    quarantined(MailboxError::Authority(
        hub_viewbase::MailboxAuthorityError::ManifestMismatch,
    ));
}
#[test]
fn missing_state_is_durable_integrity_custody() {
    quarantined(MailboxError::NotFound);
}
/// L7: a friend's message whose receive lost a compare-and-swap race is held, tried again on
/// the retry backoff, and lands then; it never ends in integrity custody.
fn lost_race_is_retried_and_lands(error: MailboxError) {
    let f = Fixture::new();
    install(&f);
    let copy = message_copies(
        &f,
        1,
        101,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "a friend's message",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    )
    .remove(0);
    let source = Fixture::stores()[0];
    let account = f.local.account();
    let peer = f.peer.account();
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    processing::quarantine(&f.store, account, source, &copy, 2000, error).unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert!(
        plan.missing.is_empty(),
        "the held copy needs no second download"
    );
    let page = f
        .store
        .mailbox()
        .claim_quarantine_page(
            account,
            32000,
            None,
            QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 1, "a lost race is tried again once due");
    let held = page.rows[0].copy.clone();
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let action = processing::receive(
        &app,
        account,
        &device,
        &[],
        source,
        held,
        processing::ReceiveTimes {
            observed_at: 2000,
            now: 32000,
        },
    )
    .unwrap();
    assert!(matches!(action, processing::Action::Committed { .. }));
    assert_eq!(
        app.store()
            .message_archive()
            .page_at(account, peer, None, 64, 32000)
            .unwrap()
            .messages
            .len(),
        1
    );
}
#[test]
fn a_lost_state_race_is_retried_and_the_message_lands() {
    lost_race_is_retried_and_lands(MailboxError::StateChanged);
}
#[test]
fn a_lost_conflict_race_is_retried_and_the_message_lands() {
    lost_race_is_retried_and_lands(MailboxError::Conflict);
}
#[test]
fn a_lost_prepared_archive_race_is_retried_and_the_message_lands() {
    lost_race_is_retried_and_lands(MailboxError::Archive(
        hub_store::MessageArchiveStoreError::PreparedStateChanged,
    ));
}
#[test]
fn stale_state_is_durable_integrity_custody() {
    quarantined(MailboxError::Stale);
}
#[test]
fn outbox_conflict_is_durable_integrity_custody() {
    quarantined(MailboxError::Outbox(Box::new(
        hub_store::OutboxStoreError::EnvelopeMismatch,
    )));
}

#[tokio::test]
async fn unaccepted_contact_two_copies_are_rejected_once_without_another_body_download() {
    let f = Fixture::new();
    install(&f);
    f.remove_peer_acceptance();
    let account = f.local.account();
    let copies = message_copies(
        &f,
        1,
        102,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "removed contact",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut receiver = RepositoryFetchReceiver::new(
        app.clone(),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    for (source, copy) in Fixture::stores().into_iter().zip(copies) {
        receiver
            .receive(source, copy.clone(), opportunity.lease())
            .await
            .unwrap();
        let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
        let plan = app
            .store()
            .mailbox()
            .plan_receive(account, source, &[id])
            .unwrap();
        assert!(plan.missing.is_empty());
        assert_eq!(plan.acknowledgements.len(), 1);
        assert_eq!(
            plan.acknowledgements[0].decode().unwrap().disposition,
            AckDisposition::REJECTED
        );
        app.store()
            .mailbox()
            .acknowledge_entries(account, source, &plan.acknowledgements)
            .unwrap();
        // MC-2 frees the confirmed ACK row; A2: a store listing the copy again is answered
        // from its tombstone with the same REJECTED ACK and no other body download.
        let relisted = app
            .store()
            .mailbox()
            .plan_receive(account, source, &[id])
            .unwrap();
        assert!(relisted.missing.is_empty());
        assert!(relisted.acknowledgements == plan.acknowledgements);
    }
    assert!(
        app.store()
            .mailbox()
            .receipt_intent_page(account, None, 64)
            .unwrap()
            .entries
            .is_empty()
    );
}

/// MB-2: an accepted contact whose own share of the receive metadata is full has its copy
/// deferred, never rejected, and the store is not asked for it again until the share has room.
#[tokio::test]
async fn a_copy_of_a_contact_at_its_full_share_is_deferred_not_rejected() {
    let f = Fixture::new();
    install(&f);
    let account = f.local.account();
    f.store
        .mailbox()
        .fill_peer_share_for_test(account, f.peer.account());
    let copies = message_copies(
        &f,
        1,
        103,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "one too many",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    );
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let mut receiver = RepositoryFetchReceiver::new(
        app.clone(),
        account,
        Arc::new(f.local.device),
        Vec::new(),
        Arc::new(|| Some(2000)),
    )
    .unwrap();
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    let (source, copy) = Fixture::stores().into_iter().zip(copies).next().unwrap();
    receiver
        .receive(source, copy.clone(), opportunity.lease())
        .await
        .unwrap();
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let plan = app
        .store()
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert!(plan.missing.is_empty(), "no other body download");
    assert!(
        plan.acknowledgements.is_empty(),
        "an accepted contact is never rejected for a full share"
    );
    app.store()
        .mailbox()
        .set_peer_share_for_test(account, f.peer.account(), 0, 0);
    let plan = app
        .store()
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert_eq!(plan.missing, vec![id], "fetched once the share has room");
}

/// MB-2: a view that is being rebuilt is not proof that the sender is a stranger. The copy of
/// an accepted contact is deferred, never rejected with a REJECTED ACK.
#[test]
fn a_rebuilding_view_does_not_reject_an_accepted_contacts_full_share_copy() {
    let f = Fixture::new();
    install(&f);
    let account = f.local.account();
    f.store
        .mailbox()
        .fill_peer_share_for_test(account, f.peer.account());
    let source = Fixture::stores()[0];
    let copy = message_copies(
        &f,
        1,
        105,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "held while rebuilding",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    )
    .remove(0);
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    hub_store::touch_account_evidence_for_test(&f.store, account);
    let result = processing::peer_share_full(
        &f.store,
        account,
        source,
        &copy,
        f.peer.account(),
        Some((1, 1)),
    );
    assert!(matches!(result, Err(MailboxError::PendingAuthority)));
    let plan = f
        .store
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert!(plan.acknowledgements.is_empty());
    assert_eq!(plan.missing, vec![id], "the copy is fetched again");
}

/// MB-2: a sender that is not an accepted contact is still rejected when its share is full.
#[test]
fn a_full_peer_share_still_rejects_a_non_contact() {
    let f = Fixture::new();
    install(&f);
    f.remove_peer_acceptance();
    let account = f.local.account();
    f.store
        .mailbox()
        .fill_peer_share_for_test(account, f.peer.account());
    let source = Fixture::stores()[0];
    let copy = message_copies(
        &f,
        1,
        104,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "not a contact",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    )
    .remove(0);
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    processing::peer_share_full(&f.store, account, source, &copy, f.peer.account(), None).unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert!(plan.missing.is_empty());
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        AckDisposition::REJECTED
    );
}

/// A mailbox serves a call's offer for some minutes past the call. A phone that comes back then
/// has the friend's messages from before and after it, in order, while the offer leaves nothing
/// behind: no quarantined copy, no session, no row in Activity, and the mailbox may drop it.
#[tokio::test]
async fn an_offer_of_a_past_call_is_dropped_between_the_friends_messages() {
    let f = Fixture::new();
    install(&f);
    let account = f.local.account();
    let peer = f.peer.account();
    let message = |id, text: &str, created_at_ms| {
        message_copies_at(
            &f,
            1,
            id,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            &hub_core::direct_message::DirectMessage::encode_text(
                text,
                None,
                hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
            )
            .unwrap(),
            created_at_ms,
        )
        .remove(0)
    };
    let source = Fixture::stores()[0];
    let before = message(106, "call me", 1_000);
    let offer = offer_copies(&f, 107, 1_000, 36_000).remove(0);
    let after = message(108, "never mind", 2_000);
    let app = Arc::new(crate::HubApp::from_shared_store(Arc::new(f.store)));
    let device = Arc::new(f.local.device);
    let receive = |copy: &hub_core::codec::CanonicalBytes<_, 278762>| {
        processing::receive(
            &app,
            account,
            &device,
            &[],
            source,
            copy.clone(),
            processing::ReceiveTimes {
                observed_at: 200_000,
                now: 200_000,
            },
        )
        .unwrap()
    };
    assert!(matches!(
        receive(&before),
        processing::Action::Committed { .. }
    ));
    assert!(matches!(receive(&offer), processing::Action::Done));
    assert!(matches!(
        receive(&after),
        processing::Action::Committed { .. }
    ));
    let messages = app
        .store()
        .message_archive()
        .page_at(account, peer, None, 64, 200_000)
        .unwrap()
        .messages;
    let mut order = messages
        .iter()
        .map(|message| (message.created_at_ms(), message.delivery_id()))
        .collect::<Vec<_>>();
    order.sort_unstable();
    let sent = |id| {
        hub_store::dm_id_fixtures::fixture_delivery(
            peer,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
            [id; 16],
        )
    };
    assert_eq!(order, [(1_000, sent(106)), (2_000, sent(108))]);

    let held = app
        .store()
        .mailbox()
        .claim_quarantine_page(
            account,
            230_000,
            None,
            QuarantineTrigger::Due,
            64,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(held.scanned, 0, "nothing of the offer is kept");
    let id = offer.decode().unwrap().header.decode().unwrap().copy_id;
    let plan = app
        .store()
        .mailbox()
        .plan_receive(account, source, &[id])
        .unwrap();
    assert!(plan.missing.is_empty(), "it is not fetched again");
    let acknowledged = plan
        .acknowledgements
        .iter()
        .map(|entry| entry.decode().unwrap())
        .find(|entry| entry.copy_id == id)
        .unwrap();
    assert_eq!(
        acknowledged.disposition,
        AckDisposition::REJECTED,
        "the mailbox may drop it"
    );
    assert!(
        app.store()
            .audio_sessions()
            .get(
                account,
                hub_core::ids::AudioSessionId::from_bytes([107; 16])
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(app.activity().recent(account, 50).unwrap().len(), 2);
}
