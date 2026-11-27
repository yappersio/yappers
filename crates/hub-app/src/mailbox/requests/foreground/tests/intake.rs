//! A pending sender's real live ingress remains bounded and cannot fill the decision document.
use super::*;
pub(super) async fn pending_sender(
    alice: &crate::LocalDeviceNode,
    bob: &Arc<HubApp>,
    runtime: &mut AccountNetworkRuntime,
    original: &hub_core::friend::FriendRequestBody,
) {
    let account = runtime.identity().account_id();
    let before = bob.store().relationships().usage(account).unwrap();
    bob.set_mailbox_foreground(false);
    for marker in [101, 102, 103] {
        let mut body = original.clone();
        let mut request = body.request.decode().unwrap();
        request.request_id = [marker; 16];
        body.request = CanonicalBytes::from_value(
            &alice
                .signing_device()
                .sign_mailbox_request(request)
                .unwrap(),
        )
        .unwrap();
        FriendRequestClient::new()
            .send_request(alice.endpoint(), runtime.endpoint_addr(), &body)
            .await
            .unwrap();
    }
    assert_eq!(
        bob.store()
            .mailbox()
            .live_request_events(account, None, 64)
            .unwrap()
            .events
            .len(),
        2,
        "fresh live identities share a two-row sender allowance"
    );
    bob.set_mailbox_foreground(true);
    for _ in 0..3 {
        runtime.reconcile_routes().await.unwrap();
    }
    let inbox = crate::MailboxInbox::new(Arc::clone(bob), account, runtime.signing_device());
    for _ in 0..4 {
        inbox.fetch(runtime.endpoint()).await.unwrap();
    }
    assert!(
        hub_store::mailbox::test_support::peer_record_jobs(bob.store(), account)
            .unwrap()
            .is_empty(),
        "consumed peer staging is reclaimed by the production inbox maintenance turn"
    );
    // Since 8bfd280e7 (owner fix, 2026-11-25) a renewed request from a pending
    // sender supersedes its pending one, and a renewal restarts the pending pair
    // at its latest request. These renewals are signed at the original's time,
    // inside the renewal pace, so they are dropped: storage stays exactly flat.
    let after = bob.store().relationships().usage(account).unwrap();
    assert_eq!(after.peer_reservation_count, before.peer_reservation_count);
    assert_eq!(
        after.materialized_document_count,
        before.materialized_document_count
    );
    assert_eq!(
        (
            after.event_count,
            after.event_bytes,
            after.record_count,
            after.saved_document_bytes
        ),
        (
            before.event_count,
            before.event_bytes,
            before.record_count,
            before.saved_document_bytes
        ),
        "a pending sender's paced renewals add nothing: {after:?}"
    );
}

pub(super) async fn decide(
    service: &CurrentService,
    alice: &Arc<HubApp>,
    bob: &Arc<HubApp>,
    request: hub_core::ids::FriendRequestId,
) {
    let mut nodes = Vec::new();
    for app in [alice, bob] {
        let now = hub_core::time::unix_now_ms_saturating();
        let node = app
            .unlock_local_device_password(
                &VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
                now,
            )
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        service.lookup(node.endpoint());
        let mut published = false;
        for _ in 0..8 {
            let now = hub_core::time::unix_now_ms_saturating();
            let card = node.prepare_local_hub_card(app, now).unwrap();
            if node.publish_local_hub_card(app, &card, now).await.is_ok() {
                published = true;
                break;
            }
        }
        assert!(
            published,
            "paired siblings' complete latest authority is published before the decision"
        );
        nodes.push(node);
    }
    // The user retries after pairing changed the requester's snapshot. This changes only
    // the existing work throttle; acceptance still downloads and verifies complete latest authority.
    let owner = bob.store().local_identity().unwrap().unwrap().account_id();
    let peer = alice
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let hash = alice
        .store()
        .mailbox()
        .current_control_image(peer)
        .unwrap()
        .unwrap()
        .row()
        .own_authority
        .decode()
        .unwrap()
        .plaintext_hash;
    bob.store()
        .mailbox()
        .admit_authority_snapshot(
            owner,
            peer,
            hash,
            hub_core::time::unix_now_ms_saturating(),
            crate::mailbox::acquisition::AcquisitionMode::ExplicitRetry([211; 16]),
        )
        .unwrap();
    let bob_node = nodes.last().unwrap();
    Box::pin(crate::send_friend_accept(
        bob,
        bob_node,
        request,
        hub_core::time::unix_now_ms_saturating(),
    ))
    .await
    .unwrap();
    for node in nodes {
        node.shutdown().await;
    }
}
