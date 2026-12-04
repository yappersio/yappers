//! Actual service signup, atomic acceptance restart and decision-before-ticket transport.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use super::*;
mod due;
mod first_contact;
mod pressure;
mod receipts;
mod switching;
use crate::{
    MailboxInbox,
    service_test_support::{ACCOUNT_PASSWORD, CurrentService},
};
use hub_core::{
    codec::CanonicalBytes,
    friend::{FriendDisplayName, FriendRequestBody},
    wire::ContactState,
};
use hub_crypto::{OsEntropy, VaultPassword};

#[test]
fn acceptance_follow_up_survives_restart_and_cannot_overtake_its_decision() {
    // The whole two-account flow, restart included, builds futures too large
    // for a debug test thread's default stack: it runs on a thread of its own
    // with room, under its own runtime.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(acceptance_follow_up_survives_restart());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn acceptance_follow_up_survives_restart() {
    let service = CurrentService::new(None).await;
    let (_a_dir, alice, a_node) = service.account().await;
    let source_router = crate::service_test_support::serve_requests(&alice, &a_node);
    let (b_dir, bob, b_node) = service.account().await;
    let account = b_node.identity().account_id();
    let peer = a_node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let invite = bob
        .current_friend_invite(b_node.signing_device(), "Bob")
        .unwrap();
    crate::import_friend_invite_on_endpoint(&alice, a_node.endpoint(), peer, &invite)
        .await
        .unwrap();
    let requested = alice
        .friend_authoring()
        .request(
            a_node.signing_device(),
            alice.current_manifest_authority(peer).unwrap(),
            alice.prepared_local_hub_card(now).unwrap().unwrap().card(),
            bob.prepared_local_hub_card(now).unwrap().unwrap().card(),
            FriendDisplayName::new("Alice".into()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    let a_card = a_node.prepare_local_hub_card(&alice, now).unwrap();
    a_node
        .publish_local_hub_card(&alice, &a_card, now)
        .await
        .unwrap();
    stage(&bob, b_node.signing_device(), &requested.request, now);
    assert_eq!(
        bob.complete_incoming_controls(b_node.endpoint(), account, b_node.shared_signing_device())
            .await
            .unwrap()
            .published,
        1
    );
    let accepted = bob
        .friend_authoring()
        .accept(
            b_node.signing_device(),
            bob.current_manifest_authority(account).unwrap(),
            bob.prepared_local_hub_card(now).unwrap().unwrap().card(),
            peer,
            requested.request_id,
            now + 1,
            &mut first_contact::decision_entropy(&requested.request),
        )
        .unwrap();
    let page = bob
        .store()
        .mailbox()
        .due_sends(account, u64::MAX, None, 64)
        .unwrap();
    let follow = page
        .rows
        .into_iter()
        .filter(|row| row.kind == InnerKind::TICKET_EXCHANGE)
        .collect::<Vec<_>>();
    assert_eq!(follow.len(), 1);
    let key = SendKey::of(&follow[0]);
    assert_eq!(
        follow[0].ext.after_decision,
        Some(accepted.delivery.envelope.delivery_id)
    );
    let original = bob
        .store()
        .mailbox()
        .load_send(key)
        .unwrap()
        .unwrap()
        .artifact
        .unwrap();
    let facts = SendOpportunity {
        now_ms: now + 2,
        live_link: false,
        live_started_at_ms: None,
        authority_ready: 3,
    };
    assert!(prepare(bob.store(), key, facts).unwrap().is_empty());
    assert!(
        bob.store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .inner
            .is_none()
    );
    bob.mailbox_resources.close_from(b_node.endpoint().id());
    b_node.shutdown().await;
    drop(bob);
    let bob = Arc::new(HubApp::open(Some(b_dir.path())).unwrap());
    service.configure(&bob);
    let node = bob
        .unlock_local_device_password(&VaultPassword::new(ACCOUNT_PASSWORD), now + 3)
        .unwrap()
        .bind(hub_net::EndpointMode::LocalOnly)
        .await
        .unwrap();
    service.lookup(node.endpoint());
    assert_eq!(
        bob.store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .artifact
            .unwrap(),
        original
    );
    let card = node.prepare_local_hub_card(&bob, now + 3).unwrap();
    node.publish_local_hub_card(&bob, &card, now + 3)
        .await
        .unwrap();
    let mailbox =
        crate::DeliveryMailboxTarget::new(&bob, account, peer, node.shared_signing_device())
            .unwrap();
    bob.delivery_retry()
        .flush_route_configured(
            node.endpoint(),
            crate::DeliveryRetryTarget {
                destination: &a_node.endpoint().addr(),
                mailbox: Some(&mailbox),
                local_device: node.signing_device(),
                local_account: account,
                peer_account: peer,
            },
            None,
            crate::delivery_retry::DeliveryRetryBatch::delivery(
                hub_core::time::unix_now_ms_saturating(),
                accepted.delivery.envelope.delivery_id,
            )
            .with_skip_direct(true),
        )
        .await
        .unwrap();
    bob.complete_mailbox_sends(node.endpoint(), account, node.shared_signing_device())
        .await
        .unwrap();
    let sent = bob.store().mailbox().load_send(key).unwrap().unwrap();
    assert_eq!(sent.row.progress, DeliveryProgress::SENT);
    assert!(sent.row.not_after.is_some());
    assert!(
        sent.row.destinations.as_slice().iter().all(|exact| exact
            .decode()
            .unwrap()
            .header
            .is_some())
    );
    first_contact::send_both_orders(&bob, &node, &accepted.delivery, &a_node.endpoint().addr())
        .await;
    let inbox = MailboxInbox::new(Arc::clone(&alice), peer, a_node.shared_signing_device());
    let first = inbox.fetch(a_node.endpoint()).await.unwrap();
    assert!(
        first.bodies >= 3,
        "decision and both DMs share one real fetch"
    );
    assert_eq!(
        alice
            .store()
            .message_archive()
            .page_at(peer, account, None, 64, now + 10_000)
            .unwrap()
            .messages
            .len(),
        2,
        "DMs sorted before and after acceptance both become visible in that fetch"
    );
    let request = alice
        .store()
        .mailbox()
        .request_intent(peer, requested.request_id.into_bytes())
        .unwrap()
        .unwrap();
    let template = CanonicalBytes::from_bytes(
        request.destinations.as_slice()[0]
            .decode()
            .unwrap()
            .copy
            .as_bytes()
            .to_vec(),
    )
    .unwrap();
    let pools = hub_store::mailbox::test_support::fill_expired_pools(
        alice.store(),
        peer,
        a_node.signing_device().device_id(),
        &template,
    )
    .unwrap();
    assert!(
        pools.into_iter().all(|count| count >= 1024),
        "all five actual pools reached their refusal: {pools:?}"
    );
    for _ in 0..3 {
        let _ = inbox.fetch(a_node.endpoint()).await.unwrap();
        alice
            .complete_incoming_controls(a_node.endpoint(), peer, a_node.shared_signing_device())
            .await
            .unwrap();
    }
    let view = alice.rebuild_account_view(peer).unwrap();
    assert!(
        view.snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == account
                && contact.state == ContactState::ACCEPTED)
    );
    assert!(
        alice
            .store()
            .mailbox()
            .load_ticket(peer, account)
            .unwrap()
            .is_some()
    );
    let exact = sent.row.destinations;
    bob.complete_mailbox_sends(node.endpoint(), account, node.shared_signing_device())
        .await
        .unwrap();
    assert!(
        bob.store()
            .mailbox()
            .load_send(key)
            .unwrap()
            .unwrap()
            .row
            .destinations
            == exact
    );
    pressure::request(&alice, &a_node, &bob, &node, pools[2]).await;
    receipts::round_trip(&alice, &a_node, &bob, &node).await;
    due::retry(&alice, &a_node, &bob, &node).await;
    node.shutdown().await;
    source_router.shutdown().await.unwrap();
    a_node.shutdown().await;
    service.shutdown().await;
}

fn stage(app: &HubApp, device: &DeviceKeyBundle, body: &FriendRequestBody, now: u64) {
    let plain = body.request.decode().unwrap();
    let staged = app
        .store()
        .mailbox()
        .prepare_live_request(plain.recipient, device, &plain, now)
        .unwrap();
    app.store()
        .mailbox()
        .stage_live_request(staged, true)
        .unwrap();
}

/// Hostile audit of land/c2 (B2.4, review minor): a re-sync answer that replaces the one still
/// pending cancels that answer's delivery, never its signed lane event, and takes the ticket
/// exchange waiting on it along, so no exchange waits for a decision that is never sent.
#[test]
fn a_replaced_resync_answer_keeps_its_event_and_strands_no_ticket_exchange() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(a_replaced_resync_answer_strands_nothing());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn a_replaced_resync_answer_strands_nothing() {
    let service = CurrentService::new(None).await;
    let (_a_dir, alice, a_node) = service.account().await;
    let _source_router = crate::service_test_support::serve_requests(&alice, &a_node);
    let (_b_dir, bob, b_node) = service.account().await;
    let account = b_node.identity().account_id();
    let peer = a_node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let invite = bob
        .current_friend_invite(b_node.signing_device(), "Bob")
        .unwrap();
    crate::import_friend_invite_on_endpoint(&alice, a_node.endpoint(), peer, &invite)
        .await
        .unwrap();
    let requested = alice
        .friend_authoring()
        .request(
            a_node.signing_device(),
            alice.current_manifest_authority(peer).unwrap(),
            alice.prepared_local_hub_card(now).unwrap().unwrap().card(),
            bob.prepared_local_hub_card(now).unwrap().unwrap().card(),
            FriendDisplayName::new("Alice".into()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    let a_card = a_node.prepare_local_hub_card(&alice, now).unwrap();
    a_node
        .publish_local_hub_card(&alice, &a_card, now)
        .await
        .unwrap();
    stage(&bob, b_node.signing_device(), &requested.request, now);
    bob.complete_incoming_controls(b_node.endpoint(), account, b_node.shared_signing_device())
        .await
        .unwrap();
    let accepted = bob
        .friend_authoring()
        .accept(
            b_node.signing_device(),
            bob.current_manifest_authority(account).unwrap(),
            bob.prepared_local_hub_card(now).unwrap().unwrap().card(),
            peer,
            requested.request_id,
            now + 1,
            &mut first_contact::decision_entropy(&requested.request),
        )
        .unwrap();
    let waiting = |decision| {
        bob.store()
            .mailbox()
            .due_sends(account, u64::MAX, None, 64)
            .unwrap()
            .rows
            .into_iter()
            .filter(|row| {
                row.kind == InnerKind::TICKET_EXCHANGE && row.ext.after_decision == Some(decision)
            })
            .collect::<Vec<_>>()
    };
    let resync = |at_ms| {
        bob.friend_authoring()
            .accept_resync(
                b_node.signing_device(),
                bob.current_manifest_authority(account).unwrap(),
                bob.prepared_local_hub_card(now).unwrap().unwrap().card(),
                peer,
                requested.request_id,
                requested.request.request.decode().unwrap(),
                None,
                at_ms,
                &mut OsEntropy,
            )
            .unwrap()
    };
    let replaced = resync(now + 2);
    let replaced_id = replaced.delivery.envelope.delivery_id;
    let staged = waiting(replaced_id);
    let answer = resync(now + 3);
    assert_eq!(
        bob.store()
            .outbox()
            .status(replaced_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Cancelled,
        "the newer re-sync answer replaces the pending one"
    );
    assert_eq!(
        bob.store()
            .outbox()
            .status(answer.delivery.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        hub_store::OutboxState::Pending
    );
    for row in &staged {
        let phase = bob
            .store()
            .mailbox()
            .load_send(SendKey::of(row))
            .unwrap()
            .unwrap()
            .row
            .phase;
        assert!(
            matches!(
                phase,
                hub_core::mailbox::storage_types::client_send::SendPhase::CANCELED
                    | hub_core::mailbox::storage_types::client_send::SendPhase::CANCEL_PENDING
            ),
            "the replaced answer's ticket exchange is cancelled with it, not left waiting: {phase:?}"
        );
    }
    assert!(
        !staged.is_empty(),
        "the replaced answer staged a ticket exchange, so the test reaches the cascade"
    );
    let lane = bob
        .store()
        .relationships()
        .load_lane_recent(
            account,
            hub_viewbase::RelationshipLaneSelector {
                event_account: account,
                peer_account: peer,
                device_id: b_node.signing_device().device_id(),
                device_generation: b_node.signing_device().generation(),
            },
        )
        .unwrap()
        .expect("the lane is kept")
        .events;
    for event in [&accepted.event, &replaced.event, &answer.event] {
        assert!(
            lane.iter()
                .any(|kept| kept.unsigned.event_id == event.unsigned.event_id),
            "a cancelled delivery never loses its signed lane event"
        );
    }
}
